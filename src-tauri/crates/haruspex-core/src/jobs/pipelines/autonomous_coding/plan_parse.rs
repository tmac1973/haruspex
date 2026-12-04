//! A guided-planning plan folder read straight into the loop's checklist,
//! with no model turn, and the command a decisions file records. Mirrors
//! `planParse.ts`.

use std::sync::OnceLock;

use regex::Regex;

use super::loop_state::{LoopPlan, PhaseInfo, PhaseVerify, TaskItem, TaskStatus};

/// A file of the plan folder, as the pipeline read it.
#[derive(Clone, Debug)]
pub struct PlanFile {
    pub name: String,
    pub content: String,
}

/// The heading the prompts tell a model to write its check command under, and
/// the one [`extract_decision_command`] reads.
pub const VERIFICATION_COMMAND_HEADING: &str = "Verification command";

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

/// Whether `name` is shaped like a guided-planning phase file.
pub fn is_phase_file(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"(?i)^phase-\d+.*\.md$").is_match(name)
}

/// The longest a checklist title gets. The whole step is in the plan file.
const MAX_TITLE_CHARS: usize = 90;

fn clip_title(title: &str) -> String {
    let t = title.trim();
    if t.chars().count() <= MAX_TITLE_CHARS {
        t.to_string()
    } else {
        format!(
            "{}…",
            t.chars().take(MAX_TITLE_CHARS - 1).collect::<String>()
        )
    }
}

fn make_item(index: usize, phase: &str, title: String, description: String) -> TaskItem {
    TaskItem {
        id: format!("{:02}", index + 1),
        title,
        description,
        status: TaskStatus::Todo,
        attempts: 0,
        phase: Some(phase.to_string()),
        repair: false,
    }
}

/// The plan folder's files as phases and items. `None` when they do not
/// follow the guided-planning template, and the model decomposes instead.
/// One phase file that does not conform makes the whole result `None`.
pub fn parse_guided_plan(files: &[PlanFile], plan_dir: &str) -> Option<LoopPlan> {
    static HEADING: OnceLock<Regex> = OnceLock::new();
    // `# Phase 02 — Title`: a dash of any length, or a colon, after the number.
    let heading_re = re(&HEADING, r"(?m)^#\s+Phase\s+0*(\d+)\s*[—–:-]\s*(\S.*?)\s*$");
    let mut phase_files: Vec<&PlanFile> = files.iter().filter(|f| is_phase_file(&f.name)).collect();
    if phase_files.is_empty() {
        return None;
    }
    phase_files.sort_by(|a, b| a.name.cmp(&b.name));

    let mut plan = LoopPlan::default();
    for file in phase_files {
        let heading = heading_re.captures(&file.content)?;
        let phase_id = format!("{:02}", plan.phases.len() + 1);
        let phase_title = heading[2].to_string();
        plan.phases.push(PhaseInfo {
            id: phase_id.clone(),
            title: phase_title.clone(),
            verify: PhaseVerify::Pending,
            repairs: 0,
            builds: 0,
        });

        let steps = extract_step_titles(&file.content);
        if steps.is_empty() {
            // No recognisable steps: one item covers the whole phase.
            plan.items.push(make_item(
                plan.items.len(),
                &phase_id,
                clip_title(&format!("Implement Phase {phase_id} — {phase_title}")),
                format!(
                    "Implement this phase in full as specified in {plan_dir}{}. Its Steps \
                     section has no individually numbered steps — read the file end to end before writing code.",
                    file.name
                ),
            ));
            continue;
        }
        let count = steps.len();
        for (k, step_title) in steps.iter().enumerate() {
            plan.items.push(make_item(
                plan.items.len(),
                &phase_id,
                clip_title(step_title),
                format!(
                    "Step {} of {count} in Phase {phase_id} (\"{phase_title}\"). Implement \
                     EXACTLY this step as specified — read it in full under \"## Steps\" in \
                     {plan_dir}{} before writing code.",
                    k + 1,
                    file.name
                ),
            ));
        }
    }
    (!plan.items.is_empty()).then_some(plan)
}

/// The text after the first match of `heading`, up to the next match of `end`.
fn section_after<'t>(text: &'t str, heading: &Regex, end: &Regex) -> Option<&'t str> {
    let start = heading.find(text)?;
    let rest = &text[start.end()..];
    Some(end.find(rest).map_or(rest, |next| &rest[..next.start()]))
}

/// `content` without its fenced code blocks: a step's code can have lines
/// that start with `1.` or `###`.
fn without_fences(content: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut held: Vec<&str> = Vec::new();
    let mut in_fence = false;
    for line in content.split('\n') {
        if !in_fence {
            if line.starts_with("```") {
                in_fence = true;
                held = vec![line];
            } else {
                out.push(line);
            }
        } else if line.starts_with("```") && line[3..].trim().is_empty() {
            in_fence = false;
            held.clear();
            out.push("");
        } else {
            held.push(line);
        }
    }
    // A fence that never closes is not a fence.
    out.extend(held);
    out.join("\n")
}

/// The step titles of a phase file's `## Steps` section, in order: its
/// `### Step N — Title` subheadings, or else its `1. Title` lines.
pub fn extract_step_titles(content: &str) -> Vec<String> {
    static STEPS: OnceLock<Regex> = OnceLock::new();
    static PEER: OnceLock<Regex> = OnceLock::new();
    static SUB: OnceLock<Regex> = OnceLock::new();
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    static NUMBERED: OnceLock<Regex> = OnceLock::new();
    let Some(section) = section_after(
        content,
        re(&STEPS, r"(?m)^##\s+Steps\b.*$"),
        re(&PEER, r"(?m)^##\s"),
    ) else {
        return Vec::new();
    };
    let no_code = without_fences(section);
    let prefix = re(&PREFIX, r"(?i)^Step\s+\d+\s*[—–:-]\s*");
    let subheadings: Vec<String> = re(&SUB, r"(?m)^###\s+(\S.*?)\s*$")
        .captures_iter(&no_code)
        .map(|m| prefix.replace(&m[1], "").into_owned())
        .collect();
    if !subheadings.is_empty() {
        return subheadings;
    }
    re(&NUMBERED, r"(?m)^(\d+)\.\s+(\S.*?)\s*$")
        .captures_iter(&no_code)
        .map(|m| m[2].to_string())
        .collect()
}

/// Whether `line` is tool-call syntax a model wrote out as text.
fn is_tool_artifact(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(
        &RE,
        r"(?i)<tool_call|</tool_call>|<function=|</function>|<parameter=",
    )
    .is_match(line)
}

/// The command a decisions file records under `## <heading>`: everything in
/// the section's first fenced block, less any tool-call artifact lines.
/// `None` without the section, or without a fence in it: a section's bare
/// text is never run.
pub fn extract_decision_command(text: &str, heading: &str) -> Option<String> {
    static END: OnceLock<Regex> = OnceLock::new();
    let heading_re = Regex::new(&format!(r"(?im)^##\s+{}\s*$", regex::escape(heading))).ok()?;
    let section = section_after(text, &heading_re, re(&END, r"(?m)^##?\s"))?;

    let mut body: Option<Vec<&str>> = None;
    let mut closed = false;
    for line in section.split('\n') {
        match &mut body {
            None if line.starts_with("```") => body = Some(Vec::new()),
            None => {}
            Some(_) if line.starts_with("```") => {
                closed = true;
                break;
            }
            Some(lines) => lines.push(line),
        }
    }
    let lines = body.filter(|_| closed)?;
    let kept = lines
        .into_iter()
        .filter(|l| !is_tool_artifact(l))
        .collect::<Vec<_>>()
        .join("\n");
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, content: &str) -> PlanFile {
        PlanFile {
            name: name.into(),
            content: content.into(),
        }
    }

    #[test]
    fn step_subheadings_become_items_with_a_pointer_to_the_plan() {
        let plan = parse_guided_plan(
            &[
                file("phase-02-cli.md", "# Phase 02: CLI\n\n## Steps\n\n1. Flags\n2.  Help text \n\n## Done when\n\n1. Not a step\n"),
                file("overview.md", "# Overview\n"),
                file(
                    "phase-01-core.md",
                    "intro\n# Phase 01 — Core\n\n## Steps\n\n### Step 1 — Parser\n\n```rs\n### not a heading\n1. not a step\n```\n\n### Step 2: Printer\n",
                ),
            ],
            "plan/x/",
        )
        .unwrap();
        assert_eq!(
            plan.phases
                .iter()
                .map(|p| (p.id.as_str(), p.title.as_str()))
                .collect::<Vec<_>>(),
            vec![("01", "Core"), ("02", "CLI")]
        );
        assert_eq!(
            plan.items
                .iter()
                .map(|i| (i.id.as_str(), i.title.as_str(), i.phase.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("01", "Parser", Some("01")),
                ("02", "Printer", Some("01")),
                ("03", "Flags", Some("02")),
                ("04", "Help text", Some("02")),
            ]
        );
        assert_eq!(
            plan.items[0].description,
            "Step 1 of 2 in Phase 01 (\"Core\"). Implement EXACTLY this step as specified — \
             read it in full under \"## Steps\" in plan/x/phase-01-core.md before writing code."
        );
    }

    #[test]
    fn a_phase_with_no_recognisable_steps_is_one_item() {
        let plan = parse_guided_plan(
            &[file(
                "Phase-1.md",
                "# Phase 1 - Everything\n\n## Steps\n\nJust build it.\n",
            )],
            "",
        )
        .unwrap();
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].title, "Implement Phase 01 — Everything");
        assert!(plan.items[0]
            .description
            .starts_with("Implement this phase in full as specified in Phase-1.md."));
    }

    #[test]
    fn files_that_do_not_follow_the_template_are_left_to_the_model() {
        assert!(parse_guided_plan(&[file("notes.md", "# Phase 01 — X\n")], "").is_none());
        assert!(parse_guided_plan(&[], "").is_none());
        // One phase file without the heading spoils the whole parse.
        assert!(parse_guided_plan(
            &[
                file("phase-01.md", "# Phase 01 — A\n\n## Steps\n\n1. One\n"),
                file("phase-02.md", "# Second phase\n\n## Steps\n\n1. Two\n"),
            ],
            ""
        )
        .is_none());
    }

    #[test]
    fn a_long_step_title_is_cut_to_ninety_characters() {
        let long = "x".repeat(120);
        let plan = parse_guided_plan(
            &[file(
                "phase-01.md",
                &format!("# Phase 01 — A\n\n## Steps\n\n1. {long}\n"),
            )],
            "",
        )
        .unwrap();
        assert_eq!(plan.items[0].title.chars().count(), 90);
        assert!(plan.items[0].title.ends_with('…'));
    }

    #[test]
    fn the_decision_command_is_the_whole_first_fence_of_its_section() {
        let text = "# Decisions\n\n## verification Command\n\nRun this:\n\n```sh\npython3 -c \"\nprint(1)\n\"\n```\n\n```sh\nsecond\n```\n\n## Other\n\n```\nother\n```\n";
        assert_eq!(
            extract_decision_command(text, VERIFICATION_COMMAND_HEADING).as_deref(),
            Some("python3 -c \"\nprint(1)\n\"")
        );
    }

    #[test]
    fn a_section_without_a_fence_or_without_the_heading_gives_no_command() {
        assert_eq!(
            extract_decision_command(
                "## Verification command\n\nnpm test\n\n# Next\n\n```\nleak\n```\n",
                VERIFICATION_COMMAND_HEADING
            ),
            None
        );
        assert_eq!(
            extract_decision_command(
                "# Decisions\n\n```\nnpm test\n```\n",
                "Verification command"
            ),
            None
        );
        // The heading must be the whole line.
        assert_eq!(
            extract_decision_command(
                "## Verification command notes\n\n```\nnpm test\n```\n",
                VERIFICATION_COMMAND_HEADING
            ),
            None
        );
    }

    #[test]
    fn tool_call_artifacts_are_dropped_from_a_recorded_command() {
        assert_eq!(
            extract_decision_command(
                "## Verification command\n\n```\n<tool_call>bash\nnpm test\n</tool_call>\n```\n",
                VERIFICATION_COMMAND_HEADING
            )
            .as_deref(),
            Some("npm test")
        );
        assert_eq!(
            extract_decision_command(
                "## Verification command\n\n```\n<function=bash>\n```\n",
                VERIFICATION_COMMAND_HEADING
            ),
            None
        );
    }
}
