//! `REPORT-sequence.md`: what a run made, for the person who comes back to
//! it. Sections and their clips (seeds, flagged checks), the joins, the
//! sound, where the project and the render are, the render's own check, and
//! every note the run made on the way.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/report.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::plan::{ClipPlan, PlanItem};
use super::progress::ClipProgress;
use super::prompts::num;
use super::spec::{Join, JoinKind, Section, SequenceSpec};

/// The rendered file's loudness (the app's `Loudness`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Loudness {
    /// Integrated loudness, LUFS.
    pub lufs: f64,
    /// Loudness range, LU.
    pub lra: f64,
    /// True peak, dBTP; `None` for silence.
    pub true_peak_db: Option<f64>,
}

/// What the render's own check found (the app's `RenderCheck`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderCheck {
    pub duration_secs: f64,
    pub expected_secs: f64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub loudness: Option<Loudness>,
    pub problems: Vec<String>,
}

/// A finished render, as its task's `result` (the app's `RenderResult`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderResult {
    /// Relative to the working folder.
    pub path: String,
    /// The same file, absolute.
    pub abs_path: String,
    pub check: Option<RenderCheck>,
}

/// A sound file the run made, by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeFile {
    pub id: String,
    pub file: String,
}

/// What the report is written from (`ReportInput`).
pub struct ReportInput<'a> {
    pub spec: &'a SequenceSpec,
    pub plan: &'a ClipPlan,
    pub clips: &'a BTreeMap<String, ClipProgress>,
    pub project: Option<&'a str>,
    pub render: Option<&'a RenderResult>,
    pub music: &'a [MadeFile],
    pub narration: &'a [MadeFile],
    pub notes: &'a [String],
    pub started_ms: i64,
    pub finished_ms: i64,
}

fn plural(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

/// How long the run took (`duration`).
fn duration(ms: i64) -> String {
    let min = (ms as f64 / 60000.0 + 0.5).floor() as i64;
    if min < 60 {
        plural(min.max(0) as usize, "minute")
    } else {
        format!("{} h {} min", min / 60, min % 60)
    }
}

/// A join in a few words (`joinText`).
fn join_text(j: Option<&Join>) -> String {
    match j.map(|j| (j.kind, j.secs)) {
        Some((JoinKind::Crossfade, secs)) => {
            format!("a {} s crossfade", num(secs.unwrap_or(1.0)))
        }
        Some((JoinKind::Transition, _)) => "a generated transition".to_string(),
        _ => "a hard cut".to_string(),
    }
}

/// Each section with its clips, and the joins between (`sectionLines`).
fn section_lines(input: &ReportInput) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (k, s) in input.spec.sections.iter().enumerate() {
        if k > 0 {
            out.push(String::new());
            out.push(format!("Then {}.", join_text(input.spec.joins.get(k - 1))));
            out.push(String::new());
        }
        let (head, prompt) = match s {
            Section::Existing(e) => {
                out.push(format!("### {}: existing clip", e.id));
                out.push(String::new());
                out.push(format!(
                    "{}{}.",
                    e.path,
                    e.in_secs
                        .map(|t| format!(" from {} s", num(t)))
                        .unwrap_or_default()
                ));
                continue;
            }
            Section::Speaking(sp) => (
                format!("{} spoken", plural(sp.lines.len(), "line")),
                &sp.prompt,
            ),
            Section::Generated(g) => (format!("{} s", num(g.seconds)), &g.prompt),
        };
        let items: Vec<_> = input
            .plan
            .items
            .iter()
            .filter_map(PlanItem::as_generate)
            .filter(|i| i.section == s.id() && i.join.is_none())
            .collect();
        out.push(format!(
            "### {}: {head}, {}",
            s.id(),
            plural(items.len(), "clip")
        ));
        out.push(String::new());
        out.push(prompt.clone());
        out.push(String::new());
        for item in items {
            let c = input.clips.get(&item.id);
            let flag = match c.and_then(|c| c.check.as_ref()) {
                Some(check) if !check.ok => format!(
                    " — **flagged:** {}",
                    check.problem.as_deref().unwrap_or_default()
                ),
                _ => String::new(),
            };
            out.push(format!(
                "- {}: {}, seed {}{flag}",
                item.id,
                c.and_then(|c| c.file.as_deref()).unwrap_or("not made"),
                c.and_then(|c| c.seed)
                    .map_or_else(|| "—".to_string(), |s| s.to_string())
            ));
        }
    }
    out
}

/// Where the render is and what its check said (`renderLines`).
fn render_lines(render: Option<&RenderResult>) -> Vec<String> {
    let Some(render) = render else {
        return vec!["Not rendered.".to_string()];
    };
    let mut lines = vec![format!("Rendered to {}.", render.path)];
    if let Some(c) = &render.check {
        let loud = c
            .loudness
            .as_ref()
            .map(|l| format!(", {:.1} LUFS", l.lufs))
            .unwrap_or_default();
        lines.push(format!(
            "{:.1} s, {}×{} at {} fps{}{loud}.",
            c.duration_secs,
            c.width,
            c.height,
            num(c.fps),
            if c.has_audio { "" } else { ", no sound" }
        ));
        lines.extend(c.problems.iter().map(|p| format!("- {p}")));
    }
    lines
}

/// The report's text (`renderSequenceReport`).
pub fn render_sequence_report(input: &ReportInput) -> String {
    let spec = input.spec;
    let flagged = input
        .clips
        .values()
        .filter(|c| c.check.as_ref().is_some_and(|k| !k.ok))
        .count();
    let mut sound: Vec<String> = vec![if spec.sound.clip_sound {
        "the clips’ own sound".to_string()
    } else {
        "the clips’ own sound muted".to_string()
    }];
    sound.extend(
        input
            .music
            .iter()
            .map(|m| format!("music {} ({})", m.id, m.file)),
    );
    if !input.narration.is_empty() {
        sound.push(format!(
            "{} in narration/",
            plural(input.narration.len(), "narration line")
        ));
    }
    let flagged_text = if flagged > 0 {
        format!(
            "; {flagged} failed the seam check twice and {} kept",
            if flagged == 1 { "was" } else { "were" }
        )
    } else {
        String::new()
    };
    let mut lines = vec![
        format!("# {}", spec.title),
        String::new(),
        spec.style.clone(),
        String::new(),
        format!(
            "Made in {}. {} at {}×{}, {} fps{flagged_text}.",
            duration(input.finished_ms - input.started_ms),
            plural(input.plan.generated().count(), "clip"),
            input.plan.width,
            input.plan.height,
            input.plan.fps
        ),
        String::new(),
        "## Sections".to_string(),
        String::new(),
    ];
    lines.extend(section_lines(input));
    lines.extend([
        String::new(),
        "## Sound".to_string(),
        String::new(),
        format!("{}.", sound.join("; ")),
        String::new(),
        "## Project and render".to_string(),
        String::new(),
        match input.project {
            Some(p) => format!("The project is {p}."),
            None => "No project was made.".to_string(),
        },
    ]);
    lines.extend(render_lines(input.render));
    if !input.notes.is_empty() {
        lines.extend([String::new(), "## Notes".to_string(), String::new()]);
        lines.extend(input.notes.iter().map(|n| format!("- {n}")));
    }
    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::plan::plan_clips;
    use super::super::progress::{ClipCheck, StepStatus};
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;

    fn clip(file: &str, seed: u64) -> ClipProgress {
        ClipProgress {
            file: Some(file.into()),
            seed: Some(seed),
            ..ClipProgress::new("k", StepStatus::Done)
        }
    }

    #[test]
    fn says_what_was_made_what_was_flagged_and_where_it_all_is() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let clips = BTreeMap::from([
            ("snow-01".to_string(), clip("generated/snow-01.webm", 7)),
            (
                "snow-02".to_string(),
                ClipProgress {
                    check: Some(ClipCheck {
                        ok: false,
                        problem: Some("the fox turned grey".into()),
                    }),
                    ..clip("generated/snow-02.webm", 8)
                },
            ),
        ]);
        let render = RenderResult {
            path: "ep1/renders/ep1.mp4".into(),
            abs_path: "/v/ep1/renders/ep1.mp4".into(),
            check: Some(RenderCheck {
                duration_secs: 120.4,
                expected_secs: 120.4,
                size_bytes: 1,
                width: 1280,
                height: 720,
                fps: 24.0,
                has_audio: true,
                loudness: Some(Loudness {
                    lufs: -14.1,
                    lra: 5.0,
                    true_peak_db: Some(-1.5),
                }),
                problems: vec![],
            }),
        };
        let music = [MadeFile {
            id: "piano".into(),
            file: "music/piano.mp3".into(),
        }];
        let notes = ["Re-anchoring is off.".to_string()];
        let report = render_sequence_report(&ReportInput {
            spec: &spec,
            plan: &plan,
            clips: &clips,
            project: Some("ep1/ep1.mlt"),
            render: Some(&render),
            music: &music,
            narration: &[],
            notes: &notes,
            started_ms: 0,
            finished_ms: 150 * 60000,
        });
        for want in [
            "# Fox seasons",
            "Made in 2 h 30 min. 25 clips at 1280×704, 24 fps; 1 failed the seam check twice and was kept.",
            "### snow: 60 s, 12 clips",
            "- snow-01: generated/snow-01.webm, seed 7",
            "- snow-02: generated/snow-02.webm, seed 8 — **flagged:** the fox turned grey",
            "Then a generated transition.",
            "music piano (music/piano.mp3)",
            "The project is ep1/ep1.mlt.",
            "120.4 s, 1280×720 at 24 fps, -14.1 LUFS.",
            "- Re-anchoring is off.",
        ] {
            assert!(report.contains(want), "{want:?} not in:\n{report}");
        }
        assert!(report.contains("- snow-03: not made, seed —"));
    }

    #[test]
    fn reads_the_render_result_the_app_returns() {
        let r: RenderResult = serde_json::from_value(serde_json::json!({
            "path": "r.mp4", "absPath": "/v/r.mp4",
            "check": {
                "durationSecs": 1.0, "expectedSecs": 1.0, "sizeBytes": 3, "width": 2,
                "height": 2, "fps": 30, "hasAudio": false, "loudness": null, "problems": ["x"]
            }
        }))
        .unwrap();
        assert_eq!(
            render_lines(Some(&r)),
            [
                "Rendered to r.mp4.",
                "1.0 s, 2×2 at 30 fps, no sound.",
                "- x"
            ]
        );
        assert_eq!(render_lines(None), ["Not rendered."]);
        assert_eq!(duration(90_000), "2 minutes");
        assert_eq!(duration(60_000), "1 minute");
    }
}
