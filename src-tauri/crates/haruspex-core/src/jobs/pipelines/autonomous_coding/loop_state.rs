//! Pure state of the coding loop: the task list, attempt counts, the
//! done/blocked transitions, and `TODO-coding.md` as markdown both ways.
//! Mirrors `loopState.ts`.
//!
//! The markdown file is the loop's ground truth. A re-run of the job resumes
//! from it, so `render(parse(x))` keeps status, attempts, titles and
//! descriptions.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::plan_parse::VERIFICATION_COMMAND_HEADING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Todo,
    Done,
    Blocked,
}

impl TaskStatus {
    fn mark(self) -> char {
        match self {
            Self::Todo => ' ',
            Self::Done => 'x',
            Self::Blocked => '!',
        }
    }

    fn of_mark(mark: &str) -> Self {
        match mark {
            "x" => Self::Done,
            "!" => Self::Blocked,
            _ => Self::Todo,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Done => "done",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskItem {
    /// The runner's own two-digit position id ("01", "02", ...).
    pub id: String,
    pub title: String,
    /// What "done" means for this item. May span lines.
    pub description: String,
    pub status: TaskStatus,
    /// Failed attempts so far.
    pub attempts: u32,
    /// The id of the item's phase. `None` in a list with no phases.
    pub phase: Option<String>,
    /// An item the runner injected to repair a phase.
    pub repair: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseVerify {
    Pending,
    Passed,
    Blocked,
}

impl PhaseVerify {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Passed => "passed",
            Self::Blocked => "blocked",
        }
    }
}

/// A verification boundary: the check runs once per phase, not once per item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseInfo {
    pub id: String,
    pub title: String,
    pub verify: PhaseVerify,
    /// Repair cycles used (a repair item and a new check make one cycle).
    pub repairs: u32,
    /// Build turns spent on the phase, with the ones that built nothing.
    pub builds: u32,
}

/// The loop's whole stored state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoopPlan {
    pub phases: Vec<PhaseInfo>,
    pub items: Vec<TaskItem>,
}

/// Repair cycles a phase gets before it is blocked.
pub const MAX_PHASE_REPAIR_CYCLES: u32 = 5;
/// Build turns a phase gets before its items are blocked.
pub const MAX_PHASE_BUILD_ATTEMPTS: u32 = 3;

fn two_digits(n: usize) -> String {
    format!("{n:02}")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn pending_phase(id: String, title: String) -> PhaseInfo {
    PhaseInfo {
        id,
        title,
        verify: PhaseVerify::Pending,
        repairs: 0,
        builds: 0,
    }
}

/// A `submit_task_list` payload as a plan, its items grouped into phases by
/// their `phase` title in order of first appearance. An item with no phase
/// goes into "Whole plan", so every item sits inside a verification boundary.
pub fn normalize_task_list_plan(raw: &Value) -> LoopPlan {
    let Some(entries) = raw.as_array() else {
        return LoopPlan::default();
    };
    let mut plan = LoopPlan::default();
    for entry in entries {
        let Some(e) = entry.as_object() else { continue };
        let title = one_line(e.get("title").and_then(Value::as_str).unwrap_or(""));
        if title.is_empty() {
            continue;
        }
        let description = e
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let phase_title = e
            .get("phase")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
            .unwrap_or("Whole plan");
        let key = one_line(phase_title);
        let phase_id = match plan
            .phases
            .iter()
            .find(|p| p.title.to_lowercase() == key.to_lowercase())
        {
            Some(p) => p.id.clone(),
            None => {
                let id = two_digits(plan.phases.len() + 1);
                plan.phases.push(pending_phase(id.clone(), key));
                id
            }
        };
        plan.items.push(TaskItem {
            id: two_digits(plan.items.len() + 1),
            title,
            description,
            status: TaskStatus::Todo,
            attempts: 0,
            phase: Some(phase_id),
            repair: false,
        });
    }
    plan
}

/// A plan with no phases gets one catch-all phase, so it is still verified.
pub fn ensure_phased(mut plan: LoopPlan) -> LoopPlan {
    if !plan.phases.is_empty() || plan.items.is_empty() {
        return plan;
    }
    plan.phases = vec![pending_phase("01".into(), "Whole plan".into())];
    for item in &mut plan.items {
        item.phase = Some("01".into());
    }
    plan
}

fn push_item(lines: &mut Vec<String>, item: &TaskItem) {
    let flags = format!(
        "attempts: {}{}",
        item.attempts,
        if item.repair { ", repair" } else { "" }
    );
    lines.push(format!(
        "- [{}] {}. {} ({flags})",
        item.status.mark(),
        item.id,
        item.title
    ));
    for dline in item.description.split('\n') {
        if !dline.trim().is_empty() {
            lines.push(format!("  {}", dline.trim_end()));
        }
    }
}

/// The plan as `TODO-coding.md`.
pub fn render_todo_plan(plan: &LoopPlan) -> String {
    let mut lines: Vec<String> = vec![
        "# Coding TODO".into(),
        String::new(),
        "Owned by the autonomous-coding run — do not edit while a run is active.".into(),
        "Marks: [ ] todo · [x] done · [!] blocked.".into(),
        String::new(),
    ];
    if plan.phases.is_empty() {
        for item in &plan.items {
            push_item(&mut lines, item);
        }
        return lines.join("\n") + "\n";
    }
    // An item whose phase matches no heading is written first, with no
    // heading: this file is the resume path, and a lost item is lost work.
    let known = |id: &Option<String>| {
        id.as_ref()
            .is_some_and(|id| plan.phases.iter().any(|p| &p.id == id))
    };
    for item in plan.items.iter().filter(|i| !known(&i.phase)) {
        push_item(&mut lines, item);
    }
    for phase in &plan.phases {
        lines.push(String::new());
        lines.push(format!(
            "## Phase {} — {} (verify: {}, repairs: {}, builds: {})",
            phase.id,
            phase.title,
            phase.verify.as_str(),
            phase.repairs,
            phase.builds
        ));
        lines.push(String::new());
        for item in plan
            .items
            .iter()
            .filter(|i| i.phase.as_deref() == Some(&phase.id))
        {
            push_item(&mut lines, item);
        }
    }
    lines.join("\n") + "\n"
}

fn item_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^- \[([ x!])\] (\d{2,})\. (.+?)(?: \(attempts: (\d+)(, repair)?\))?$").unwrap()
    })
}

fn phase_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^## Phase (\d{2,}) — (.+?) \(verify: (pending|passed|blocked), repairs: (\d+)(?:, builds: (\d+))?\)$",
        )
        .unwrap()
    })
}

/// A `TODO-coding.md` as a plan. `None` when no item parses: not a state to
/// resume. Lines it does not know are skipped.
pub fn parse_todo_plan(text: &str) -> Option<LoopPlan> {
    let mut plan = LoopPlan::default();
    let mut current_phase: Option<String> = None;
    // Whether lines indented by two spaces still belong to the last item.
    let mut in_item = false;
    for line in text.split('\n') {
        if let Some(ph) = phase_re().captures(line) {
            current_phase = Some(ph[1].to_string());
            plan.phases.push(PhaseInfo {
                id: ph[1].to_string(),
                title: ph[2].trim().to_string(),
                verify: match &ph[3] {
                    "passed" => PhaseVerify::Passed,
                    "blocked" => PhaseVerify::Blocked,
                    _ => PhaseVerify::Pending,
                },
                repairs: ph[4].parse().unwrap_or(0),
                // Absent in a file written before builds were counted.
                builds: ph.get(5).and_then(|b| b.as_str().parse().ok()).unwrap_or(0),
            });
            in_item = false;
            continue;
        }
        if let Some(m) = item_re().captures(line) {
            plan.items.push(TaskItem {
                id: m[2].to_string(),
                title: m[3].trim().to_string(),
                description: String::new(),
                status: TaskStatus::of_mark(&m[1]),
                attempts: m.get(4).and_then(|a| a.as_str().parse().ok()).unwrap_or(0),
                phase: current_phase.clone(),
                repair: m.get(5).is_some(),
            });
            in_item = true;
            continue;
        }
        let continues =
            line.starts_with("  ") && line[2..].chars().next().is_some_and(|c| !c.is_whitespace());
        if in_item && continues {
            if let Some(item) = plan.items.last_mut() {
                if !item.description.is_empty() {
                    item.description.push('\n');
                }
                item.description.push_str(line[2..].trim_end());
            }
        } else if line.trim().is_empty() {
            // A blank line ends the description.
            in_item = false;
        }
    }
    (!plan.items.is_empty()).then_some(plan)
}

/// The item the next iteration works on: the first still to do.
pub fn next_actionable(items: &[TaskItem]) -> Option<&TaskItem> {
    items.iter().find(|i| i.status == TaskStatus::Todo)
}

/// Mark every item of a phase done, when its build turn ends. Whether the
/// work passes is the phase's `verify`, settled afterwards.
pub fn mark_phase_items_done(plan: &mut LoopPlan, phase_id: &str) {
    for item in &mut plan.items {
        if item.phase.as_deref() == Some(phase_id) && item.status == TaskStatus::Todo {
            item.status = TaskStatus::Done;
        }
    }
}

pub fn mark_done(items: &mut [TaskItem], id: &str) {
    for item in items.iter_mut().filter(|i| i.id == id) {
        item.status = TaskStatus::Done;
    }
}

/// Count one failed attempt. At `max_attempts` the item is blocked; returns
/// whether it is.
pub fn record_failure(items: &mut [TaskItem], id: &str, max_attempts: u32) -> bool {
    let mut blocked = false;
    for item in items.iter_mut().filter(|i| i.id == id) {
        item.attempts += 1;
        blocked = item.attempts >= max_attempts;
        item.status = if blocked {
            TaskStatus::Blocked
        } else {
            TaskStatus::Todo
        };
    }
    blocked
}

/// The phase to verify now: still pending, with items, none of them to do.
/// "None to do", not "all done": a failed repair is blocked, and the check
/// still runs again after it.
pub fn phase_needing_verify(plan: &LoopPlan) -> Option<&PhaseInfo> {
    plan.phases.iter().find(|phase| {
        if phase.verify != PhaseVerify::Pending {
            return false;
        }
        let mut members = plan
            .items
            .iter()
            .filter(|i| i.phase.as_deref() == Some(&phase.id))
            .peekable();
        members.peek().is_some() && members.all(|i| i.status != TaskStatus::Todo)
    })
}

pub fn set_phase_verify(plan: &mut LoopPlan, phase_id: &str, verify: PhaseVerify) {
    for phase in plan.phases.iter_mut().filter(|p| p.id == phase_id) {
        phase.verify = verify;
    }
}

/// Count a build turn that built nothing. Under the limit the phase stays to
/// do; at the limit its items and its verification are blocked. Returns the
/// count, and whether the limit was reached.
pub fn record_phase_build_failure(plan: &mut LoopPlan, phase_id: &str) -> (u32, bool) {
    let builds = plan
        .phases
        .iter()
        .find(|p| p.id == phase_id)
        .map_or(0, |p| p.builds)
        + 1;
    let exhausted = builds >= MAX_PHASE_BUILD_ATTEMPTS;
    for phase in plan.phases.iter_mut().filter(|p| p.id == phase_id) {
        phase.builds = builds;
        if exhausted {
            phase.verify = PhaseVerify::Blocked;
        }
    }
    if exhausted {
        for item in &mut plan.items {
            if item.phase.as_deref() == Some(phase_id) && item.status == TaskStatus::Todo {
                item.status = TaskStatus::Blocked;
                item.attempts = MAX_PHASE_BUILD_ATTEMPTS;
            }
        }
    }
    (builds, exhausted)
}

/// Count a build turn that did build.
pub fn record_phase_build(plan: &mut LoopPlan, phase_id: &str) {
    for phase in plan.phases.iter_mut().filter(|p| p.id == phase_id) {
        phase.builds += 1;
    }
}

fn last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// The last repair's own diagnosis, kept from its end: that is where a failed
/// repair says what to try next.
fn previous_repair_section(note: Option<&str>) -> String {
    let t = note.map(str::trim).unwrap_or("");
    if t.is_empty() {
        return String::new();
    }
    let clipped = if t.chars().count() <= 3000 {
        t.to_string()
    } else {
        format!("[… start of note omitted]\n{}", last_chars(t, 3000))
    };
    format!(
        "The previous repair cycle failed. Don't repeat what it tried; if its note names \
         the fix, do that.\n\nPrevious repair note:\n{clipped}\n\n"
    )
}

/// Start a repair cycle: count it on the phase and add a repair item that
/// carries the failed check's output, right after the phase's last item.
/// Existing ids never change: PROGRESS notes and commits already name them.
pub fn begin_repair_cycle(
    plan: &mut LoopPlan,
    phase_id: &str,
    failure_output: &str,
    previous_repair_note: Option<&str>,
) -> TaskItem {
    let cycle = plan
        .phases
        .iter()
        .find(|p| p.id == phase_id)
        .map_or(0, |p| p.repairs)
        + 1;
    let max_id = plan
        .items
        .iter()
        .filter_map(|i| i.id.parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    let item = TaskItem {
        id: two_digits(max_id + 1),
        title: format!("Repair phase {phase_id} (cycle {cycle}/{MAX_PHASE_REPAIR_CYCLES})"),
        description: format!(
            "Phase {phase_id} verification failed. Diagnose from the output below, fix the \
             cause, and make the phase verification pass. Verification re-runs after this \
             item regardless of the outcome you report. If the verification COMMAND itself \
             is broken (shell errors, wrong path), fix it under \"## {VERIFICATION_COMMAND_HEADING}\" in \
             DECISIONS-coding.md — the runner re-reads it before every check.\n\n\
             The phase plan is the specification; tests written during this run are not. If a \
             failing test asserts something the plan doesn't require, or two tests demand \
             opposite behaviour, change the tests to match the plan instead of bending the code.\n\n\
             {}Verification output:\n{}",
            previous_repair_section(previous_repair_note),
            clip_note(failure_output, 3000)
        ),
        status: TaskStatus::Todo,
        attempts: 0,
        phase: Some(phase_id.to_string()),
        repair: true,
    };
    let after = plan
        .items
        .iter()
        .rposition(|i| i.phase.as_deref() == Some(phase_id))
        .map_or(0, |idx| idx + 1);
    plan.items.insert(after, item.clone());
    for phase in plan.phases.iter_mut().filter(|p| p.id == phase_id) {
        phase.repairs = cycle;
    }
    item
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopSummary {
    pub done: usize,
    pub blocked: usize,
    pub todo: usize,
    pub total: usize,
}

pub fn summarize(items: &[TaskItem]) -> LoopSummary {
    let count = |status| items.iter().filter(|i| i.status == status).count();
    LoopSummary {
        done: count(TaskStatus::Done),
        blocked: count(TaskStatus::Blocked),
        todo: count(TaskStatus::Todo),
        total: items.len(),
    }
}

/// One line an item, with no descriptions, for an iteration prompt.
pub fn render_overview(items: &[TaskItem]) -> String {
    items
        .iter()
        .map(|i| {
            let attempts = if i.attempts > 0 {
                format!(" (attempts: {})", i.attempts)
            } else {
                String::new()
            };
            format!("- [{}] {}. {}{attempts}", i.status.mark(), i.id, i.title)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The start of a progress note, for the prompt. The whole note still goes to
/// `PROGRESS-coding.md`.
pub fn clip_note(note: &str, max_chars: usize) -> String {
    let t = note.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        format!(
            "{}\n[… note truncated for the prompt tail]",
            t.chars().take(max_chars).collect::<String>()
        )
    }
}

/// [`clip_note`]'s length when the caller names none.
pub const NOTE_CHARS: usize = 1500;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, status: TaskStatus, phase: Option<&str>) -> TaskItem {
        TaskItem {
            id: id.into(),
            title: format!("Item {id}"),
            description: String::new(),
            status,
            attempts: 0,
            phase: phase.map(String::from),
            repair: false,
        }
    }

    fn phase(id: &str, title: &str) -> PhaseInfo {
        pending_phase(id.into(), title.into())
    }

    #[test]
    fn a_task_list_is_grouped_into_phases_in_order_of_first_appearance() {
        let plan = normalize_task_list_plan(&json!([
            { "title": "  Scaffold   the project ", "description": " a ", "phase": "Setup" },
            { "title": "Engine", "phase": "Game  engine" },
            { "title": "More setup", "phase": "setup" },
            { "title": "", "phase": "Setup" },
            "not an object",
            { "title": "Loose" }
        ]));
        assert_eq!(
            plan.phases
                .iter()
                .map(|p| (p.id.as_str(), p.title.as_str()))
                .collect::<Vec<_>>(),
            vec![("01", "Setup"), ("02", "Game engine"), ("03", "Whole plan")]
        );
        assert_eq!(
            plan.items
                .iter()
                .map(|i| (i.id.as_str(), i.title.as_str(), i.phase.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("01", "Scaffold the project", Some("01")),
                ("02", "Engine", Some("02")),
                ("03", "More setup", Some("01")),
                ("04", "Loose", Some("03")),
            ]
        );
        assert_eq!(plan.items[0].description, "a");
        assert_eq!(
            normalize_task_list_plan(&json!("nope")),
            LoopPlan::default()
        );
    }

    #[test]
    fn a_plan_with_no_phases_gets_one_and_a_phased_one_is_left_alone() {
        let plan = ensure_phased(LoopPlan {
            phases: vec![],
            items: vec![item("01", TaskStatus::Todo, None)],
        });
        assert_eq!(plan.phases, vec![phase("01", "Whole plan")]);
        assert_eq!(plan.items[0].phase.as_deref(), Some("01"));
        assert_eq!(ensure_phased(LoopPlan::default()), LoopPlan::default());
        let phased = LoopPlan {
            phases: vec![phase("01", "A")],
            items: vec![item("01", TaskStatus::Todo, Some("01"))],
        };
        assert_eq!(ensure_phased(phased.clone()), phased);
    }

    #[test]
    fn the_todo_file_round_trips_status_attempts_phases_and_descriptions() {
        let mut blocked = item("03", TaskStatus::Blocked, Some("02"));
        blocked.attempts = 3;
        blocked.repair = true;
        blocked.description = "line one\nline two".into();
        let plan = LoopPlan {
            phases: vec![
                PhaseInfo {
                    verify: PhaseVerify::Passed,
                    repairs: 2,
                    builds: 1,
                    ..phase("01", "Core")
                },
                phase("02", "CLI (flags)"),
            ],
            items: vec![
                item("01", TaskStatus::Done, Some("01")),
                item("02", TaskStatus::Todo, Some("02")),
                blocked,
            ],
        };
        let text = render_todo_plan(&plan);
        assert!(text.starts_with("# Coding TODO\n\nOwned by the autonomous-coding run"));
        assert!(text.contains("## Phase 01 — Core (verify: passed, repairs: 2, builds: 1)"));
        assert!(text.contains("- [!] 03. Item 03 (attempts: 3, repair)\n  line one\n  line two\n"));
        assert_eq!(parse_todo_plan(&text), Some(plan));
    }

    #[test]
    fn a_legacy_file_with_no_phase_headings_or_build_counts_still_parses() {
        let plan = parse_todo_plan(
            "# Coding TODO\n\n- [x] 01. One (attempts: 0)\n  what done means\n\n  not a description\n- [ ] 02. Two\n\n\
             ## Phase 02 — Old (verify: pending, repairs: 1)\n\n- [ ] 03. Three (attempts: 1)\n[... truncated]\n",
        )
        .unwrap();
        assert_eq!(plan.items.len(), 3);
        assert_eq!(plan.items[0].description, "what done means");
        assert_eq!(plan.items[0].phase, None);
        assert_eq!(plan.items[1].attempts, 0);
        assert_eq!(plan.items[2].phase.as_deref(), Some("02"));
        assert_eq!(plan.phases[0].builds, 0);
        assert_eq!(plan.phases[0].repairs, 1);
        assert_eq!(parse_todo_plan("# Nothing here\n"), None);
    }

    #[test]
    fn an_item_whose_phase_has_no_heading_is_still_written() {
        let plan = LoopPlan {
            phases: vec![phase("01", "A")],
            items: vec![
                item("01", TaskStatus::Todo, Some("09")),
                item("02", TaskStatus::Todo, Some("01")),
            ],
        };
        let text = render_todo_plan(&plan);
        let orphan = text.find("01. Item 01").unwrap();
        assert!(orphan < text.find("## Phase 01").unwrap());
    }

    #[test]
    fn a_failure_is_counted_and_blocks_at_the_limit() {
        let mut items = vec![item("01", TaskStatus::Todo, None)];
        assert!(!record_failure(&mut items, "01", 2));
        assert_eq!((items[0].attempts, items[0].status), (1, TaskStatus::Todo));
        assert!(record_failure(&mut items, "01", 2));
        assert_eq!(items[0].status, TaskStatus::Blocked);
        assert_eq!(next_actionable(&items), None);
        mark_done(&mut items, "01");
        assert_eq!(items[0].status, TaskStatus::Done);
        assert_eq!(items[0].attempts, 2);
    }

    #[test]
    fn a_phase_is_verified_once_none_of_its_items_is_still_to_do() {
        let mut plan = LoopPlan {
            phases: vec![phase("01", "A"), phase("02", "B"), phase("03", "Empty")],
            items: vec![
                item("01", TaskStatus::Done, Some("01")),
                item("02", TaskStatus::Todo, Some("01")),
                item("03", TaskStatus::Blocked, Some("02")),
            ],
        };
        // Phase 01 still has work; 02's only item is blocked, which counts.
        assert_eq!(
            phase_needing_verify(&plan).map(|p| p.id.as_str()),
            Some("02")
        );
        set_phase_verify(&mut plan, "02", PhaseVerify::Passed);
        assert_eq!(phase_needing_verify(&plan), None);
        mark_phase_items_done(&mut plan, "01");
        assert_eq!(
            phase_needing_verify(&plan).map(|p| p.id.as_str()),
            Some("01")
        );
    }

    #[test]
    fn a_build_that_built_nothing_is_retried_then_blocks_the_phase() {
        let mut plan = LoopPlan {
            phases: vec![phase("01", "A")],
            items: vec![
                item("01", TaskStatus::Todo, Some("01")),
                item("02", TaskStatus::Done, Some("01")),
            ],
        };
        assert_eq!(record_phase_build_failure(&mut plan, "01"), (1, false));
        assert_eq!(plan.items[0].status, TaskStatus::Todo);
        assert_eq!(record_phase_build_failure(&mut plan, "01"), (2, false));
        assert_eq!(record_phase_build_failure(&mut plan, "01"), (3, true));
        assert_eq!(plan.phases[0].verify, PhaseVerify::Blocked);
        assert_eq!(
            (plan.items[0].status, plan.items[0].attempts),
            (TaskStatus::Blocked, MAX_PHASE_BUILD_ATTEMPTS)
        );
        assert_eq!(plan.items[1].status, TaskStatus::Done);
        record_phase_build(&mut plan, "01");
        assert_eq!(plan.phases[0].builds, 4);
    }

    #[test]
    fn a_repair_item_follows_its_phase_and_never_renumbers_the_rest() {
        let mut plan = LoopPlan {
            phases: vec![phase("01", "A"), phase("02", "B")],
            items: vec![
                item("01", TaskStatus::Done, Some("01")),
                item("02", TaskStatus::Done, Some("02")),
            ],
        };
        let repair = begin_repair_cycle(&mut plan, "01", "FAIL: 1 test", None);
        assert_eq!(repair.id, "03");
        assert_eq!(repair.title, "Repair phase 01 (cycle 1/5)");
        assert!(repair.repair);
        assert!(repair
            .description
            .ends_with("Verification output:\nFAIL: 1 test"));
        assert!(repair
            .description
            .contains("fix it under \"## Verification command\" in DECISIONS-coding.md"));
        assert!(!repair.description.contains("Previous repair note"));
        assert_eq!(
            plan.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["01", "03", "02"]
        );
        assert_eq!(plan.phases[0].repairs, 1);

        let second = begin_repair_cycle(&mut plan, "01", "still", Some(" try tests/data "));
        assert_eq!(second.id, "04");
        assert_eq!(second.title, "Repair phase 01 (cycle 2/5)");
        assert!(second
            .description
            .contains("Previous repair note:\ntry tests/data\n\nVerification output:\nstill"));
    }

    #[test]
    fn a_long_previous_note_keeps_its_end_and_a_long_output_its_start() {
        let mut plan = LoopPlan {
            phases: vec![phase("01", "A")],
            items: vec![item("01", TaskStatus::Done, Some("01"))],
        };
        let note = format!("{}THE END", "a".repeat(4000));
        let output = format!("START{}", "b".repeat(4000));
        let repair = begin_repair_cycle(&mut plan, "01", &output, Some(&note));
        assert!(repair.description.contains("[… start of note omitted]\n"));
        assert!(repair
            .description
            .contains("THE END\n\nVerification output:\nSTART"));
        assert!(repair
            .description
            .ends_with("[… note truncated for the prompt tail]"));
    }

    #[test]
    fn the_summary_and_overview_count_and_mark_each_item() {
        let mut second = item("02", TaskStatus::Blocked, None);
        second.attempts = 3;
        let items = vec![
            item("01", TaskStatus::Done, None),
            second,
            item("03", TaskStatus::Todo, None),
        ];
        assert_eq!(
            summarize(&items),
            LoopSummary {
                done: 1,
                blocked: 1,
                todo: 1,
                total: 3
            }
        );
        assert_eq!(
            render_overview(&items),
            "- [x] 01. Item 01\n- [!] 02. Item 02 (attempts: 3)\n- [ ] 03. Item 03"
        );
        assert_eq!(clip_note("  short  ", NOTE_CHARS), "short");
        assert_eq!(
            clip_note("abcdef", 3),
            "abc\n[… note truncated for the prompt tail]"
        );
    }
}
