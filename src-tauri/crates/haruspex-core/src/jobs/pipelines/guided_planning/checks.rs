//! The rules guided planning applies in code, with no model: what a clean
//! verdict is, which findings block, when a phase file is malformed, and what
//! a verification command would need on disk. Each one is the rule of the same
//! name in `src/lib/agent/jobs/types/guided-planning/pipeline.ts`.

use std::sync::LazyLock;

use regex::Regex;

/// Review rounds a full verification takes at most.
pub const MAX_VERIFY_ROUNDS: u32 = 5;
/// Tries a write, or an outline, gets before the run fails.
pub const MAX_WRITE_ATTEMPTS: u32 = 3;
/// Tries a mechanical repair gets. Running out is not a failure.
pub const MAX_COMMAND_REPAIR_ATTEMPTS: u32 = 2;
/// The overview section the coding run reads its check command from.
pub const VERIFICATION_COMMAND_HEADING: &str = "Verification command";

const MIN_PHASE_FILE_CHARS: usize = 400;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Whether a verifier's reply says the plan has no problems. The reply must
/// start with the words: a reply that explains why it cannot say them is not a pass.
pub fn is_plan_clean(verdict: &str) -> bool {
    verdict.trim().to_uppercase().starts_with("PLAN OK")
}

/// A verdict's bullets, sorted by whether they stop a coding run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Findings {
    pub blocking: Vec<String>,
    pub advisory: Vec<String>,
}

/// Sort a verdict's bullets. Only category `(c)`, embedded code, is advisory;
/// a bullet with any other tag, or none, blocks. Lines that are not bullets
/// are not findings.
pub fn classify_findings(verdict: &str) -> Findings {
    static TAG: LazyLock<Regex> = LazyLock::new(|| re(r"^\(([A-Za-z])\)"));
    let mut out = Findings::default();
    if is_plan_clean(verdict) {
        return out;
    }
    for raw in verdict.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix(['-', '*']) else {
            continue;
        };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let text = rest.trim_start().to_string();
        let advisory = TAG
            .captures(&text)
            .is_some_and(|c| c[1].eq_ignore_ascii_case("c"));
        if advisory {
            out.advisory.push(text);
        } else {
            out.blocking.push(text);
        }
    }
    out
}

/// How a verification ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyOutcome {
    /// The last review found nothing.
    pub clean: bool,
    /// The last review's findings; empty when clean.
    pub open_problems: String,
    /// Reviews run.
    pub rounds: u32,
}

/// What a finished verification step shows, and what the coding run inherits.
#[derive(Debug, PartialEq, Eq)]
pub struct VerificationSummary {
    pub message: String,
    pub findings: Vec<String>,
}

/// The step's closing line for `outcome`. `lite` is the one-round mode.
pub fn verification_summary(lite: bool, outcome: &VerifyOutcome) -> VerificationSummary {
    if outcome.clean {
        let message = if lite {
            "Verification: lite (1 round) — no problems found"
        } else {
            "Plan verified — dependency-ordered, no deferred decisions"
        };
        return VerificationSummary {
            message: message.into(),
            findings: Vec::new(),
        };
    }
    let found = classify_findings(&outcome.open_problems);
    let counts = format!(
        "{} blocking, {} advisory",
        found.blocking.len(),
        found.advisory.len()
    );
    let message = if lite {
        format!(
            "Verification: lite (1 round) — revised once for {counts}, not re-checked. \
             They go to the coding run as open findings:\n\n{}",
            outcome.open_problems
        )
    } else {
        format!(
            "Verification finished with problems still open — {counts}. \
             Review before approving:\n\n{}",
            outcome.open_problems
        )
    };
    let mut findings = found.blocking;
    findings.extend(found.advisory);
    VerificationSummary { message, findings }
}

/// What is wrong with a phase file as written, or `None`. It catches a file
/// that lost its start or its end; whether the plan is any good is the
/// verifier's question.
pub fn phase_file_problem(rel_path: &str, text: &str) -> Option<String> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"^#\s"));
    static DEPENDS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)depends\s+on\b"));
    static ROLLBACK: LazyLock<Regex> = LazyLock::new(|| re(r"(?im)^##\s+rollback\b"));

    let trimmed = text.trim();
    let len = trimmed.encode_utf16().count();
    if len < MIN_PHASE_FILE_CHARS {
        return Some(format!(
            "{rel_path} is only {len} characters long — it looks truncated or empty"
        ));
    }
    let first_line = trimmed.lines().next().unwrap_or_default().trim();
    if !HEADING.is_match(first_line) {
        let shown: String = first_line.chars().take(60).collect();
        return Some(format!(
            "{rel_path} starts with \"{shown}\" instead of a \"# Phase NN — <title>\" heading \
             — the beginning of the file is missing"
        ));
    }
    let mut missing = Vec::new();
    if !DEPENDS.is_match(text) {
        missing.push("a \"Depends on:\" line");
    }
    if !ROLLBACK.is_match(text) {
        missing.push("a \"## Rollback\" section (the file looks truncated)");
    }
    if missing.is_empty() {
        None
    } else {
        Some(format!("{rel_path} is missing {}", missing.join(", ")))
    }
}

/// The source files a command names, relative to the working folder. Globs,
/// folders, absolute paths and paths that leave the folder name no file to check.
pub fn source_paths_in(command: &str) -> Vec<String> {
    static SOURCE_PATH: LazyLock<Regex> = LazyLock::new(|| {
        re(concat!(
            r"[A-Za-z0-9_./-]+\.(?:py|pyw|js|mjs|cjs|jsx|ts|tsx|rs|go|rb|java|kt|kts|c|h|cc|cpp",
            r"|hpp|cs|php|swift|sh|bash|zsh|lua|pl|sql|html|css|toml|cfg|ini|json|ya?ml)\b"
        ))
    });
    let mut out: Vec<String> = Vec::new();
    for found in SOURCE_PATH.find_iter(command) {
        let raw = found.as_str();
        // `~/x.py` matches from its slash, so the first test covers it too.
        if raw.starts_with('/') || raw.contains("..") {
            continue;
        }
        let rel = raw.strip_prefix("./").unwrap_or(raw);
        if !rel.is_empty() && !out.iter().any(|p| p == rel) {
            out.push(rel.to_string());
        }
    }
    out
}

/// The first fenced block under `## <heading>` in `text`, with lines of leaked
/// tool-call syntax dropped. `None` when the section has no fence: plain text
/// there is never taken for a command.
pub fn extract_decision_command(text: &str, heading: &str) -> Option<String> {
    static NEXT_HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^##?\s"));
    static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"(?ms)^```[^\n]*\n(.*?)^```"));
    static ARTIFACT: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)<tool_call|</tool_call>|<function=|</function>|<parameter="));

    let start = Regex::new(&format!(r"(?im)^##\s+{}\s*$", regex::escape(heading))).ok()?;
    let rest = &text[start.find(text)?.end()..];
    let section = match NEXT_HEADING.find(rest) {
        Some(next) => &rest[..next.start()],
        None => rest,
    };
    let body = FENCE.captures(section)?.get(1)?.as_str();
    let kept = body
        .lines()
        .filter(|l| !ARTIFACT.is_match(l))
        .collect::<Vec<_>>()
        .join("\n");
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_string())
}

/// One phase of an outline, as the runner numbered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    /// Two digits, by position.
    pub nn: String,
    pub title: String,
    /// Where its file goes, relative to the working folder.
    pub rel_path: String,
    pub depends_on: Vec<String>,
    pub summary: String,
}

/// Why a test-runner command cannot pass at every phase boundary of this
/// outline, or `None`. It fires when the first phase that mentions tests is
/// not the first phase.
pub fn test_suite_ordering_problem(command: Option<&str>, phases: &[Phase]) -> Option<String> {
    static TEST_RUNNER: LazyLock<Regex> = LazyLock::new(|| {
        re(concat!(
            r"(?i)\b(pytest|unittest|jest|vitest|mocha|jasmine|rspec|phpunit|ctest|go\s+test",
            r"|cargo\s+test|mvn\s+test|gradle\s+test|dotnet\s+test",
            r"|(npm|yarn|pnpm)\s+(run\s+)?test)\b"
        ))
    });
    static TEST_PHASE: LazyLock<Regex> = LazyLock::new(|| {
        re(r"(?i)\btests?\b|\btesting\b|\bspecs?\b|test suite|test harness|pytest|vitest|jest")
    });

    let command = command?;
    if phases.len() < 2 || !TEST_RUNNER.is_match(command) {
        return None;
    }
    let idx = phases
        .iter()
        .position(|p| TEST_PHASE.is_match(&format!("{} {}", p.title, p.summary)))?;
    if idx == 0 {
        return None;
    }
    let late = &phases[idx];
    let earlier = phases[..idx]
        .iter()
        .map(|p| p.nn.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "phase {} (\"{}\") is where this plan creates its tests, but the verification command \
         `{}` runs that suite as EVERY phase completes — so phase(s) {earlier} would be verified \
         by a test run with nothing to collect, which fails",
        late.nn,
        late.title,
        command.trim()
    ))
}

/// A lowercase file-name part made from `s`: letters and digits, dashes between.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Number the phases a model submitted by position, and name their files.
/// The model's own ids only say what depends on what.
pub fn normalize_outline(raw: &[serde_json::Value], out_dir: &str) -> Vec<Phase> {
    let nn_of = |i: usize| format!("{:02}", i + 1);
    let text = |p: &serde_json::Value, key: &str| {
        p.get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let id_to_nn: std::collections::HashMap<String, String> = raw
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((text(p, "id"), nn_of(i))).filter(|(id, _)| !id.is_empty()))
        .collect();
    raw.iter()
        .enumerate()
        .map(|(i, p)| {
            let nn = nn_of(i);
            let title = Some(text(p, "title"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Phase {nn}"));
            let depends_on = p
                .get("depends_on")
                .and_then(|v| v.as_array())
                .map(|deps| {
                    deps.iter()
                        .filter_map(|d| d.as_str().map(str::trim).filter(|d| !d.is_empty()))
                        .map(|d| id_to_nn.get(d).cloned().unwrap_or_else(|| d.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let slug = Some(slugify(&title))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "phase".into());
            Phase {
                rel_path: format!("{out_dir}phase-{nn}-{slug}.md"),
                nn,
                title,
                depends_on,
                summary: text(p, "summary"),
            }
        })
        .collect()
}

/// The outline as the phase writer reads it: one line a phase.
pub fn render_outline(phases: &[Phase]) -> String {
    phases
        .iter()
        .map(|p| {
            let mut line = format!("Phase {} — {}", p.nn, p.title);
            if !p.depends_on.is_empty() {
                line.push_str(&format!(" (depends on {})", p.depends_on.join(", ")));
            }
            if !p.summary.is_empty() {
                line.push_str(&format!(": {}", p.summary));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The outline as the user reviews it: a bold heading and a paragraph a phase.
pub fn render_outline_for_review(phases: &[Phase]) -> String {
    phases
        .iter()
        .map(|p| {
            let mut block = format!("**Phase {} — {}**", p.nn, p.title);
            if !p.depends_on.is_empty() {
                block.push_str(&format!(" · depends on {}", p.depends_on.join(", ")));
            }
            if !p.summary.is_empty() {
                block.push_str(&format!("\n\n{}", p.summary));
            }
            block
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A phase file with everything the write-time gate looks at.
    fn good_phase() -> String {
        [
            "# Phase 02 — CSS Styling",
            "",
            "Depends on: 01",
            "Enables: 03",
            "",
            "## Goal",
            "",
            "Style the board so it reads clearly at a glance.",
            "",
            "## Steps",
            "",
            "1. Add the palette custom properties to `:root` — background, surface,",
            "   accent, and the four per-stat border colours used by the score panel.",
            "2. Lay the score panel out as a flex row of four compact stat cards, each",
            "   wrapping to a column on narrow viewports so nothing overflows.",
            "3. Give each card a distinct border colour drawn from the palette above.",
            "4. Style the on-screen keyboard keys, including the :disabled state that",
            "   Phase 05 relies on when a letter has already been guessed.",
            "",
            "## Files touched",
            "",
            "- `styles.css` (new)",
            "",
            "## Build gate",
            "",
            "The page renders with the full palette applied and no unstyled flash.",
            "",
            "## Rollback",
            "",
            "Revert the commit; no later phase builds on it yet.",
        ]
        .join("\n")
    }

    #[test]
    fn a_well_formed_phase_file_passes() {
        assert_eq!(phase_file_problem("phase-02.md", &good_phase()), None);
    }

    #[test]
    fn an_empty_or_stub_phase_file_is_truncated() {
        let empty = phase_file_problem("plan/phase-07.md", "").unwrap();
        assert!(empty.contains("truncated or empty"), "{empty}");
        assert!(empty.contains("plan/phase-07.md"));
        let stub = phase_file_problem(
            "phase-02.md",
            "# Phase 02 — CSS Styling\n\nDepends on: 01\n",
        );
        assert!(stub.unwrap().contains("truncated or empty"));
    }

    #[test]
    fn a_phase_file_that_starts_partway_through_is_missing_its_heading() {
        let fragment = format!("### 9. Score panel\n\n{}", "x".repeat(500));
        let problem = phase_file_problem("phase-02.md", &fragment).unwrap();
        assert!(problem.contains("heading"), "{problem}");
        assert!(problem.contains("### 9. Score panel"));
    }

    #[test]
    fn a_phase_file_needs_its_depends_on_line() {
        let no_deps = good_phase().replace("Depends on: 01", "Follows: 01");
        let problem = phase_file_problem("phase-02.md", &no_deps).unwrap();
        assert!(problem.contains("Depends on"), "{problem}");
    }

    #[test]
    fn a_phase_file_with_no_rollback_section_lost_its_tail() {
        let good = good_phase();
        let truncated = &good[..good.find("\n## Rollback").unwrap()];
        let problem = phase_file_problem("phase-02.md", truncated).unwrap();
        assert!(problem.contains("Rollback"), "{problem}");
        assert!(problem.contains("truncated"));
    }

    #[test]
    fn harmless_variations_of_a_phase_file_pass() {
        let g = good_phase();
        let variations = [
            g.replace("## Steps", "## Implementation Steps"),
            g.replace("## Goal", "## Objective"),
            g.replace("Depends on: 01", "Depends On: Phase 01"),
            g.replace("Depends on: 01", "**Depends on:** 01"),
            g.replace("# Phase 02 — CSS Styling", "# Phase 2: CSS Styling"),
            format!("\n\n{g}"),
            g.replace("## Rollback", "## rollback"),
            g.replace("## Rollback", "##   Rollback"),
            g.replace("## Rollback", "## Rollback Plan"),
        ];
        for v in variations {
            assert_eq!(phase_file_problem("phase-02.md", &v), None, "{v}");
        }
    }

    #[test]
    fn only_a_reply_that_starts_with_plan_ok_is_clean() {
        assert!(is_plan_clean("PLAN OK"));
        assert!(is_plan_clean("\n\n  plan ok\n"));
        assert!(!is_plan_clean("ORDERING: phase 03 depends on phase 05"));
        assert!(!is_plan_clean(
            "I can't say PLAN OK because phase 02 is truncated"
        ));
    }

    const PROBLEMS: &str = "- (a) phase-02-api.md: depends on phase 03\n\
                            - (c) phase-04-engine.md: the update loop is a full implementation";

    #[test]
    fn only_embedded_code_findings_are_advisory() {
        let found = classify_findings(&format!(
            "Problems found:\n{PROBLEMS}\n* (C) phase-05.md: a pasted test suite\n\
             - phase-06.md: says TBD\n-not a bullet"
        ));
        assert_eq!(
            found.blocking,
            [
                "(a) phase-02-api.md: depends on phase 03",
                "phase-06.md: says TBD"
            ]
        );
        assert_eq!(found.advisory.len(), 2);
        assert_eq!(classify_findings("PLAN OK"), Findings::default());
    }

    #[test]
    fn a_clean_outcome_reads_differently_in_each_mode() {
        let clean = VerifyOutcome {
            clean: true,
            open_problems: String::new(),
            rounds: 1,
        };
        let full = verification_summary(false, &clean);
        assert_eq!(
            full.message,
            "Plan verified — dependency-ordered, no deferred decisions"
        );
        assert!(full.findings.is_empty());
        assert_eq!(
            verification_summary(true, &clean).message,
            "Verification: lite (1 round) — no problems found"
        );
    }

    #[test]
    fn open_problems_are_counted_and_carried_blocking_first() {
        let open = VerifyOutcome {
            clean: false,
            open_problems: PROBLEMS.into(),
            rounds: 1,
        };
        let lite = verification_summary(true, &open);
        assert!(lite.message.starts_with(
            "Verification: lite (1 round) — revised once for 1 blocking, 1 advisory, not \
             re-checked. They go to the coding run as open findings:\n\n- (a)"
        ));
        assert_eq!(lite.findings.len(), 2);
        assert!(lite.findings[0].starts_with("(a)"));
        let full = verification_summary(false, &open);
        assert!(full.message.starts_with(
            "Verification finished with problems still open — 1 blocking, 1 advisory. Review \
             before approving:\n\n"
        ));
    }

    #[test]
    fn a_command_names_the_source_files_it_needs() {
        let paths = |c: &str| source_paths_in(c);
        assert_eq!(paths("python3 -m py_compile hangman.py"), ["hangman.py"]);
        assert_eq!(paths("node --check src/index.js"), ["src/index.js"]);
        assert_eq!(paths("tsc --noEmit src/main.ts"), ["src/main.ts"]);
        assert_eq!(paths("rustc --emit=metadata src/lib.rs"), ["src/lib.rs"]);
        assert_eq!(paths("bash scripts/check.sh"), ["scripts/check.sh"]);
        assert_eq!(
            paths("python3 -m py_compile ./src/a.py && ruff check src/a.py"),
            ["src/a.py"]
        );
    }

    #[test]
    fn whole_project_commands_globs_and_outside_paths_name_no_file() {
        for cmd in [
            "python3 -m compileall -q .",
            "python3 -m pytest -q",
            "npm test",
            "cargo check",
            "go build ./...",
            "python3 -m pytest tests/",
            "python3 -m py_compile src/*.py",
            "wc -l /usr/share/dict/words.txt",
            "python3 -m py_compile ~/scratch/x.py",
            "python3 -m py_compile ../other/x.py",
        ] {
            assert!(source_paths_in(cmd).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn the_command_is_the_whole_first_fence_of_its_section() {
        let overview = "# App — Project Overview\n\n## Constraints\nNone.\n\n\
                        ## Verification command\n\nRun this:\n\n```bash\n<tool_call>bash\n\
                        python3 -m pytest -q\n```\n\n## Decisions\n\n```\nnot this\n```\n";
        assert_eq!(
            extract_decision_command(overview, VERIFICATION_COMMAND_HEADING).as_deref(),
            Some("python3 -m pytest -q")
        );
        let bare = "## Verification command\n\nnpm test\n\n## Decisions\n\n```\nnot this\n```\n";
        assert_eq!(
            extract_decision_command(bare, VERIFICATION_COMMAND_HEADING),
            None
        );
        assert_eq!(
            extract_decision_command("# Overview", VERIFICATION_COMMAND_HEADING),
            None
        );
    }

    fn phase(nn: &str, title: &str, summary: &str) -> Phase {
        Phase {
            nn: nn.into(),
            title: title.into(),
            rel_path: String::new(),
            depends_on: Vec::new(),
            summary: summary.into(),
        }
    }

    fn tests_last() -> Vec<Phase> {
        vec![
            phase("01", "Core game logic", ""),
            phase("02", "Curses rendering layer", ""),
            phase("03", "Main loop and entry point", ""),
            phase("04", "Pytest test suite", ""),
        ]
    }

    #[test]
    fn a_test_command_fails_a_plan_that_builds_its_suite_late() {
        for cmd in [
            "python3 -m pytest -q",
            "npm test",
            "yarn test",
            "go test ./...",
            "cargo test",
            "npx vitest run",
        ] {
            let problem = test_suite_ordering_problem(Some(cmd), &tests_last()).unwrap();
            assert!(problem.contains("phase 04"), "{cmd}: {problem}");
            assert!(problem.contains("01, 02, 03"));
            assert!(problem.contains("nothing to collect"));
        }
        let in_summary = [
            phase("01", "Scaffold", "Create the package layout."),
            phase("02", "Engine", "Build the engine and its unit tests."),
        ];
        let problem = test_suite_ordering_problem(Some("pytest -q"), &in_summary).unwrap();
        assert!(problem.contains("phase 02"));
    }

    #[test]
    fn the_ordering_rule_stays_quiet_when_it_does_not_apply() {
        let last = tests_last();
        let mut first = last[..3].to_vec();
        first[0] = phase("01", "Core game logic and its pytest suite", "");
        assert_eq!(
            test_suite_ordering_problem(Some("python3 -m pytest -q"), &first),
            None
        );
        for cmd in [
            "python3 -m compileall -q .",
            "cargo check",
            "tsc --noEmit",
            "npm run lint",
        ] {
            assert_eq!(test_suite_ordering_problem(Some(cmd), &last), None, "{cmd}");
        }
        assert_eq!(
            test_suite_ordering_problem(Some("npm test"), &last[..3]),
            None
        );
        assert_eq!(test_suite_ordering_problem(None, &last), None);
        assert_eq!(test_suite_ordering_problem(Some("pytest -q"), &[]), None);
        assert_eq!(
            test_suite_ordering_problem(Some("pytest -q"), &[phase("01", "Tests", "")]),
            None
        );
    }

    #[test]
    fn the_runner_numbers_phases_by_position_and_names_their_files() {
        let raw = [
            json!({ "id": "a", "title": "Core: the Engine!", "summary": " Rules. " }),
            json!({ "id": "b", "title": "  ", "depends_on": ["a", "zz", 3, ""] }),
            json!({ "id": "c", "title": "—", "depends_on": ["b"], "summary": "Polish." }),
        ];
        let phases = normalize_outline(&raw, "plan/app/");
        assert_eq!(phases[0].rel_path, "plan/app/phase-01-core-the-engine.md");
        assert_eq!(phases[0].summary, "Rules.");
        assert_eq!(phases[1].title, "Phase 02");
        assert_eq!(phases[1].rel_path, "plan/app/phase-02-phase-02.md");
        assert_eq!(phases[1].depends_on, ["01", "zz"]);
        assert_eq!(phases[2].rel_path, "plan/app/phase-03-phase.md");
        assert_eq!(
            render_outline(&phases),
            "Phase 01 — Core: the Engine!: Rules.\n\
             Phase 02 — Phase 02 (depends on 01, zz)\n\
             Phase 03 — — (depends on 02): Polish."
        );
        assert_eq!(
            render_outline_for_review(&phases[..2]),
            "**Phase 01 — Core: the Engine!**\n\nRules.\n\n\
             **Phase 02 — Phase 02** · depends on 01, zz"
        );
    }
}
