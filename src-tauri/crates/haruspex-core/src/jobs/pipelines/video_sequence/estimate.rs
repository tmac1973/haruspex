//! How long a run will take. Before any clip exists the time is unknown: no
//! table of model speeds is kept, since one server's LTX and another's differ
//! many times over. Once the first clip is made, its wall time stands for
//! every clip.
//!
//! Ports `src/lib/sequence/spec/estimate.ts`.

use super::plan::ClipPlan;
use super::spec::Sound;

/// The run's size, and its time once one clip's is known (`RunEstimate`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunEstimate {
    /// Clips the video model makes, transitions included.
    pub clips: usize,
    pub music: usize,
    pub narration: usize,
    /// `None` until a clip's time is known.
    pub minutes: Option<u64>,
    pub note: String,
}

fn plural(n: impl Into<u64>, w: &str) -> String {
    let n = n.into();
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

/// The run's size, and its time from `secs_per_clip` when one has been
/// measured (`estimateRun`). `sound` is the spec's, when there is one.
pub fn estimate_run(
    plan: &ClipPlan,
    secs_per_clip: Option<f64>,
    sound: Option<&Sound>,
) -> RunEstimate {
    let clips = plan.generated().count();
    let music = sound.map_or(0, |s| s.music.len());
    let narration = sound.map_or(0, |s| s.narration.len());
    let minutes = secs_per_clip
        .filter(|s| *s > 0.0)
        .map(|s| ((clips as f64 * s) / 60.0 + 0.5).floor() as u64);
    let mut parts = vec![plural(clips as u64, "clip")];
    if music > 0 {
        parts.push(plural(music as u64, "music bed"));
    }
    if narration > 0 {
        parts.push(plural(narration as u64, "narration line"));
    }
    let what = parts.join(", ");
    let note = match minutes {
        None => format!("{what}. How long it takes is unknown until the first clip is made."),
        Some(m) => format!(
            "{what}: about {} at the first clip's pace.",
            plural(m, "minute")
        ),
    };
    RunEstimate {
        clips,
        music,
        narration,
        minutes,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::super::plan::plan_clips;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;

    #[test]
    fn says_the_time_from_the_first_clips_pace() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let e = estimate_run(&plan, Some(260.0), Some(&spec.sound));
        assert_eq!(
            (e.clips, e.music, e.narration, e.minutes),
            (25, 1, 0, Some(108))
        );
        assert_eq!(
            e.note,
            "25 clips, 1 music bed: about 108 minutes at the first clip's pace."
        );
    }

    #[test]
    fn does_not_guess_before_a_clip_is_made() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let e = estimate_run(&plan, None, Some(&spec.sound));
        assert_eq!(e.minutes, None);
        assert_eq!(
            e.note,
            "25 clips, 1 music bed. How long it takes is unknown until the first clip is made."
        );
    }
}
