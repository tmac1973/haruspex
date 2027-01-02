//! `REPORT-models.md`: what a 3D models run made, written beside the spec.
//! Ports `src/lib/agent/jobs/types/model-generation/report.ts`; the markdown
//! is the TypeScript's, byte for byte.
//!
//! Each model's state, its sheets and its open problems, so a model marked
//! needs work says why without anyone re-running the checker.

use crate::jobs::specs::assets::{is_js_whitespace, js_number_string};

use super::attempts::{attempt_dir, ModelStage};
use super::spec::{ModelSpec, REPORT_NAME};
use super::state::{ClipsState, EntryState, EntryStatus};

/// The report lands beside the spec.
pub fn models_report_path(spec_path: &str) -> String {
    match spec_path.rfind('/') {
        Some(slash) => format!("{}/{REPORT_NAME}", &spec_path[..slash]),
        None => REPORT_NAME.to_string(),
    }
}

/// `to` as seen from the folder `from_dir` (`""` is the working folder);
/// both relative.
pub fn relative_path(from_dir: &str, to: &str) -> String {
    let from: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let target: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let mut shared = 0;
    while shared < from.len() && shared + 1 < target.len() && from[shared] == target[shared] {
        shared += 1;
    }
    let ups = std::iter::repeat_n("..", from.len() - shared);
    ups.chain(target[shared..].iter().copied())
        .collect::<Vec<_>>()
        .join("/")
}

/// The word for an entry's state.
pub fn state_word(status: EntryStatus) -> &'static str {
    match status {
        EntryStatus::Pending => "not built",
        EntryStatus::Done => "done",
        EntryStatus::NeedsWork => "needs work",
        EntryStatus::Skipped => "skipped",
    }
}

/// A cell's text, safe inside a markdown table row.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// Creation's and animation's problems together: what is open on the model.
fn open_problems(state: &EntryState) -> Vec<String> {
    let clips = state.clips.as_ref().map_or(&[][..], |c| &c.problems[..]);
    state.problems.iter().chain(clips).cloned().collect()
}

/// What the report is written from.
pub struct ModelReportInput<'a> {
    pub spec: &'a ModelSpec,
    pub states: &'a [EntryState],
    /// Where the report is written, so its image links resolve from there.
    pub report_path: &'a str,
    pub create_label: &'a str,
    pub animate_label: &'a str,
}

/// The summary table, also the run's final output (`modelReportTable`).
/// `states` holds one state per entry, in spec order.
pub fn model_report_table(spec: &ModelSpec, states: &[EntryState]) -> String {
    let mut lines = vec![
        "| Model | State | Height | Parts | Clips | Problems |".to_string(),
        "|---|---|---|---|---|---|".to_string(),
    ];
    for (e, s) in spec.entries.iter().zip(states) {
        let problems = if s.status == EntryStatus::Skipped {
            String::new()
        } else {
            open_problems(s).join(" ")
        };
        let or_dash = |t: String| if t.is_empty() { "—".to_string() } else { t };
        let parts = if e.parts.is_empty() {
            "—".to_string()
        } else {
            cell(&e.parts.join(", "))
        };
        let clips = if e.clips.is_empty() {
            "—".to_string()
        } else {
            let names: Vec<&str> = e.clips.iter().map(|c| c.name.as_str()).collect();
            cell(&names.join(", "))
        };
        lines.push(format!(
            "| {} | {} | {} m | {parts} | {clips} | {} |",
            cell(&e.title),
            state_word(s.status),
            js_number_string(e.height_m),
            or_dash(cell(&problems))
        ));
    }
    lines.join("\n")
}

/// Which attempt each stage kept, with every attempt's folder linked by its
/// own (`attemptsLine`). `None` for an entry no stage judged.
pub fn attempts_line(
    entry_dir: &str,
    attempts: u32,
    kept: Option<u32>,
    clips: Option<&ClipsState>,
) -> Option<String> {
    let one = |stage: ModelStage, label: &str, count: u32, kept: Option<u32>| {
        (count > 0).then(|| {
            let plural = if count == 1 { "" } else { "s" };
            let kept = kept
                .map(|k| format!(", kept `{}`", attempt_dir(entry_dir, stage, k)))
                .unwrap_or_default();
            format!("{label}: {count} attempt{plural}{kept}")
        })
    };
    let parts: Vec<String> = [
        one(ModelStage::Create, "Creation", attempts, kept),
        one(
            ModelStage::Animate,
            "Animation",
            clips.map_or(0, |c| c.attempts),
            clips.and_then(|c| c.kept),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| format!("{}.", parts.join(". ")))
}

/// Runs of three or more newlines as two (`/\n{3,}/g`).
fn squeeze_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0;
    for c in text.chars() {
        if c == '\n' {
            run += 1;
            continue;
        }
        if run > 0 {
            out.push_str(if run >= 3 { "\n\n" } else { &"\n\n"[..run] });
            run = 0;
        }
        out.push(c);
    }
    if run > 0 {
        out.push_str(if run >= 3 { "\n\n" } else { &"\n\n"[..run] });
    }
    out
}

/// The whole report (`renderModelReport`).
pub fn render_model_report(input: &ModelReportInput<'_>) -> String {
    let ModelReportInput {
        spec,
        states,
        report_path,
        ..
    } = input;
    let report_dir = report_path.rfind('/').map_or("", |s| &report_path[..s]);
    let link = |path: &str| relative_path(report_dir, path);

    let mut lines: Vec<String> = vec![
        "# 3D models report".into(),
        String::new(),
        format!(
            "Built on {}; animated on {}.",
            input.create_label, input.animate_label
        ),
        String::new(),
        model_report_table(spec, states),
    ];
    for (e, s) in spec.entries.iter().zip(states.iter()) {
        let files = e.files();
        lines.extend([
            String::new(),
            format!("## {} (`{}`) — {}", e.title, e.id, state_word(s.status)),
            String::new(),
        ]);
        if s.glb {
            lines.push(format!("Model: [{}.glb]({})", e.id, link(&files.glb)));
            lines.push(String::new());
        }
        if s.sheet.as_deref().is_some_and(|x| !x.is_empty()) {
            lines.push(format!("![{}]({})", e.title, link(&files.sheet)));
            lines.push(String::new());
        }
        for name in s.clips.iter().flat_map(|c| &c.sheets) {
            lines.push(format!(
                "![{} — {name}]({})",
                e.title,
                link(&files.clip_sheet(name))
            ));
            lines.push(String::new());
        }
        if let Some(kept) = attempts_line(&e.dir, s.attempts, s.kept, s.clips.as_ref()) {
            lines.push(kept);
            lines.push(String::new());
        }
        if let Some(note) = s.note.as_deref().filter(|n| !n.is_empty()) {
            lines.push(format!("Review note: {note}"));
            lines.push(String::new());
        }
        let problems = if s.status == EntryStatus::Skipped {
            Vec::new()
        } else {
            open_problems(s)
        };
        if !problems.is_empty() {
            lines.extend(["Open problems:".to_string(), String::new()]);
            lines.extend(problems.iter().map(|p| format!("- {p}")));
            lines.push(String::new());
        }
        if !s.warnings.is_empty() {
            lines.extend(["Warnings:".to_string(), String::new()]);
            lines.extend(s.warnings.iter().map(|w| format!("- {w}")));
            lines.push(String::new());
        }
    }

    let text = squeeze_blank_lines(&lines.join("\n"));
    format!("{}\n", text.trim_end_matches(is_js_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::{model_dir, ModelClip, ModelEntry};
    use crate::jobs::pipelines::model_generation::state::{initial_entry_states, ClipsStatus};

    fn spec() -> ModelSpec {
        let entry = |id: &str, title: &str, clips: bool| ModelEntry {
            id: id.into(),
            title: title.into(),
            description: format!("A {id}."),
            height_m: 1.0,
            parts: if clips { vec!["Hip_L".into()] } else { vec![] },
            clips: if clips {
                vec![ModelClip {
                    name: "Walk".into(),
                    seconds: 1.0,
                    looping: true,
                    airborne: None,
                    action: "walks".into(),
                }]
            } else {
                vec![]
            },
            dir: model_dir(id),
            ..ModelEntry::default()
        };
        ModelSpec {
            style: String::new(),
            entries: vec![
                entry("knight", "Knight", true),
                entry("tree", "Tree", false),
                entry("rock", "Rock", false),
            ],
        }
    }

    fn states(s: &ModelSpec) -> Vec<EntryState> {
        let mut st = initial_entry_states(s);
        st[0].status = EntryStatus::Done;
        st[0].glb = true;
        st[0].sheet = Some("data:".into());
        st[0].clips = Some(ClipsState {
            status: ClipsStatus::Done,
            problems: vec![],
            rounds: 1,
            sheets: vec!["Walk".into()],
            attempts: 3,
            kept: Some(3),
        });
        st[1].status = EntryStatus::NeedsWork;
        st[1].glb = true;
        st[1].sheet = Some("data:".into());
        st[1].problems = vec!["Height is 1.4 m; the spec says 1 m (±10%).".into()];
        st[1].warnings = vec!["2 meshes have no name.".into()];
        st[2].status = EntryStatus::Skipped;
        st
    }

    fn report() -> String {
        let s = spec();
        let st = states(&s);
        let path = models_report_path("assets/haruspex-models.json");
        render_model_report(&ModelReportInput {
            spec: &s,
            states: &st,
            report_path: &path,
            create_label: "argon-4",
            animate_label: "ThinkingCap-3.8-27B",
        })
    }

    #[test]
    fn names_both_models() {
        assert!(report().contains("Built on argon-4; animated on ThinkingCap-3.8-27B."));
    }

    #[test]
    fn has_a_row_per_model_done_needs_work_and_skipped() {
        let md = report();
        assert!(md.contains("| Knight | done | 1 m | Hip_L | Walk | — |"));
        assert!(md.contains(
            "| Tree | needs work | 1 m | — | — | Height is 1.4 m; the spec says 1 m (±10%). |"
        ));
        assert!(md.contains("| Rock | skipped | 1 m | — | — | — |"));
    }

    #[test]
    fn links_the_sheets_from_the_reports_folder() {
        let md = report();
        assert!(md.contains("![Knight](generated/model/knight/sheet.png)"));
        assert!(md.contains("![Knight — Walk](generated/model/knight/clip-walk.png)"));
        assert!(md.contains("Model: [knight.glb](generated/model/knight/knight.glb)"));
    }

    #[test]
    fn lists_open_problems_and_warnings() {
        let md = report();
        assert!(md.contains("Open problems:\n\n- Height is 1.4 m"));
        assert!(md.contains("Warnings:\n\n- 2 meshes have no name."));
    }

    /// The whole text, as the window renders it (checked with node).
    #[test]
    fn renders_the_whole_report_exactly() {
        let expected = "# 3D models report\n\nBuilt on argon-4; animated on \
            ThinkingCap-3.8-27B.\n\n| Model | State | Height | Parts | Clips | Problems |\n\
            |---|---|---|---|---|---|\n| Knight | done | 1 m | Hip_L | Walk | — |\n| Tree | \
            needs work | 1 m | — | — | Height is 1.4 m; the spec says 1 m (±10%). |\n| Rock | \
            skipped | 1 m | — | — | — |\n\n## Knight (`knight`) — done\n\nModel: \
            [knight.glb](generated/model/knight/knight.glb)\n\n\
            ![Knight](generated/model/knight/sheet.png)\n\n![Knight — \
            Walk](generated/model/knight/clip-walk.png)\n\nAnimation: 3 attempts, kept \
            `assets/generated/model/knight/attempts/animate-03/`.\n\n## Tree (`tree`) — needs \
            work\n\nModel: [tree.glb](generated/model/tree/tree.glb)\n\n\
            ![Tree](generated/model/tree/sheet.png)\n\nOpen problems:\n\n- Height is 1.4 m; the \
            spec says 1 m (±10%).\n\nWarnings:\n\n- 2 meshes have no name.\n\n## Rock (`rock`) — \
            skipped\n";
        assert_eq!(report(), expected);
    }

    #[test]
    fn puts_the_report_beside_the_spec() {
        assert_eq!(
            models_report_path("plan/arena/models.json"),
            "plan/arena/REPORT-models.md"
        );
        assert_eq!(models_report_path("models.json"), "REPORT-models.md");
    }

    #[test]
    fn walks_up_out_of_a_plan_folder() {
        assert_eq!(
            relative_path("plan/arena", "assets/generated/model/a/sheet.png"),
            "../../assets/generated/model/a/sheet.png"
        );
        assert_eq!(relative_path("", "assets/a.png"), "assets/a.png");
        assert_eq!(relative_path("assets", "assets/a.png"), "a.png");
    }

    #[test]
    fn names_each_stages_count_and_the_attempt_kept() {
        let dir = "assets/generated/model/knight/";
        let clips = ClipsState {
            status: ClipsStatus::NeedsWork,
            problems: vec![],
            rounds: 3,
            sheets: vec![],
            attempts: 7,
            kept: Some(2),
        };
        assert_eq!(
            attempts_line(dir, 1, Some(1), Some(&clips)).as_deref(),
            Some(
                "Creation: 1 attempt, kept `assets/generated/model/knight/attempts/create-01/`. \
                 Animation: 7 attempts, kept \
                 `assets/generated/model/knight/attempts/animate-02/`."
            )
        );
        assert_eq!(attempts_line(dir, 0, None, None), None);
    }

    #[test]
    fn squeezes_blank_lines_as_the_regex_does() {
        assert_eq!(
            squeeze_blank_lines("a\n\n\n\nb\nc\n\nd\n\n\n"),
            "a\n\nb\nc\n\nd\n\n"
        );
    }
}
