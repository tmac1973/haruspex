//! The prompts of an autonomous-coding run: preflight, decompose, the loop,
//! the report and the README. The text is `prompts.ts`'s, line for line.

use super::plan_parse::VERIFICATION_COMMAND_HEADING;

/// A command the run refused because it reached outside the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundaryRefusal {
    pub command: String,
    pub reasons: Vec<String>,
}

fn add(lines: &mut Vec<String>, more: &[&str]) {
    lines.extend(more.iter().map(|l| (*l).to_string()));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellStage {
    Preflight,
    Unattended,
}

/// The shell rules of every stage that can call `run_command`.
fn shell_safety_rules(lines: &mut Vec<String>, stage: ShellStage) {
    add(lines, &["", "SCRATCH FILES AND SHELL SAFETY:"]);
    if stage == ShellStage::Preflight {
        add(
            lines,
            &[
                "A command the app classes as risky stops the run on an approval modal.",
                "The questions you ask are the last thing this user should have to answer —",
                "never make them approve a shell command on top of that.",
            ],
        );
    } else {
        add(
            lines,
            &[
                "Commands the app classes as risky are BLOCKED — nobody is present to",
                "approve one, so the attempt costs you the turn and changes nothing.",
            ],
        );
    }
    add(
        lines,
        &[
            "Never run: `sudo`; `rm` with -r or -f; `dd`; `mkfs`; `pkill`/`killall`/",
            "`kill -9`; `curl … | sh`; reboot/shutdown/halt; or a redirect into /etc.",
            "Scratch files are fine and need no permission: write them to the scratch",
            "folder named under WORKING DIRECTORY, never into the working directory — and",
            "then LEAVE THEM THERE. Do not tidy up. The app clears that folder on its own,",
            "and the cleanup command is exactly the one that gets stopped; a leftover",
            "scratch file costs nothing, deleting it costs an approval or a turn.",
            "",
            "YOUR BOUNDARY IS THE PROJECT DIRECTORY:",
            "Work only inside it. Never read, query or call Haruspex itself — its data",
            "directory, its database, its source, or the servers it runs on localhost",
            "(the chat model, speech, the image engine, the image backend). Commands",
            "that do are blocked. If something outside the project stops you — art the",
            "chain failed to make, a service that is down — say so in your report;",
            "never produce the missing input some other way.",
        ],
    );
}

/// What a turn that may start background commands is told about them.
pub fn background_rules() -> String {
    [
        "",
        "",
        "SERVERS AND WATCHERS:",
        "A program that does not exit on its own (a dev server, a watcher) goes in",
        "the background: run_command with background:true returns an id at once.",
        "Read its output with command_output and stop it with command_stop. The app",
        "stops whatever you leave running when your turn ends, so the runner's",
        "verification and the next turn never find it: they start their own.",
    ]
    .join("\n")
}

/// How a loop turn hands reading to subtasks, when it has `delegate`.
fn subtask_rules(lines: &mut Vec<String>, subtasks: bool) {
    if !subtasks {
        return;
    }
    add(
        lines,
        &[
            "",
            "SUBTASKS:",
            "`delegate` (mode \"read\") hands a reading task to a helper agent. It starts",
            "with an empty context in the project, reads and searches, and returns a short",
            "report with paths and line numbers. Use it for questions that need many files",
            "read — \"find every caller of X and how it handles errors\", \"work out how the",
            "tests set up Y\" — not for one file you could read yourself. Put independent",
            "questions in several delegate calls in ONE response: they run at the same",
            "time. Write each task in full; the helper cannot see this conversation. It",
            "cannot change files: make every change yourself.",
        ],
    );
}

/// Web rules for a stage that can still ask the user.
fn interview_research_rules(lines: &mut Vec<String>, asked_in: &str) {
    add(
        lines,
        &[
            "",
            "WEB RESEARCH (web_search, research_url):",
            "Your training has a cutoff; the web does not. Use it in exactly two ways:",
            "- CHECK, without being asked: before you rely on a fact that goes stale —",
            "  the current version of a package or tool, whether a library or API still",
            "  exists or is deprecated, current install or CLI syntax — confirm it. One",
            "  or two searches per fact, then move on. Do not browse for ideas,",
            "  background reading, or options nobody asked about.",
        ],
    );
    lines.push(format!(
        "- SURVEY, only when asked: if {asked_in} asks you to research"
    ));
    add(
        lines,
        &[
            "  something (\"research the PDF libraries and give me a choice\"), do that",
            "  properly, here: find the real candidates, then offer them as the options",
            "  of ONE `ask_user_question`, each with its trade-off in the description.",
            "  Present the choice; do not make it for the user.",
            "Give research_url a specific `focus`. Put what you learned that the plan",
            "relies on — versions, APIs, the chosen library and why — in the file you",
            "write: later stages read the files, never this conversation.",
        ],
    );
}

/// Web rules for a stage whose decisions are all made.
fn write_research_rules(lines: &mut Vec<String>) {
    add(
        lines,
        &[
            "",
            "WEB RESEARCH (web_search, research_url):",
            "Every decision is already made — do not research alternatives to one.",
            "Use the web only to CHECK a fact you are about to write that goes stale:",
            "the current version of a package, whether an API still exists, current",
            "install or CLI syntax. One or two searches per fact. If the message you",
            "were given explicitly asks you to research something, do that and apply",
            "what you find. Give research_url a specific `focus`.",
        ],
    );
}

/// What a preflight is told besides the plan folder.
#[derive(Clone, Debug, Default)]
pub struct PreflightBrief<'a> {
    pub web_research: bool,
    pub interactive: bool,
    pub open_findings: &'a [String],
    pub asset_spec_path: Option<&'a str>,
    pub missing_assets: &'a [String],
    pub models_spec_path: Option<&'a str>,
    pub missing_models: &'a [String],
}

/// Stage 0: the last moment a person is there. Find every open decision,
/// settle it, record it, then report readiness with `submit_preflight`.
pub fn preflight_prompt(plan_dir: &str, decisions_path: &str, brief: &PreflightBrief) -> String {
    let interactive = brief.interactive;
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "You are running the PREFLIGHT for an autonomous coding job. After this",
            "session the run is FULLY UNATTENDED — the user starts it and walks away, and",
            "nothing can ask them anything mid-run.",
        ],
    );
    if interactive {
        add(
            &mut l,
            &[
                "This is the LAST moment a human is",
                "available. Your single job: make sure no decision is left open.",
                "",
                "HOW TO ASK THE USER ANYTHING (critical):",
                "The ONLY way to ask is to CALL the `ask_user_question` tool with a `question`",
                "string and an `options` array of {label, description}. The user cannot answer",
                "prose — a question written as text is discarded and the session stalls. Ask",
                "EXACTLY ONE question per tool call. For a \"which of these…\" question where",
                "several answers can apply, set `allow_multiple: true` (checkboxes).",
            ],
        );
    } else {
        add(
            &mut l,
            &[
                "NOBODY IS AVAILABLE NOW EITHER. This run was started automatically by a",
                "guided-planning run that has already finished, so there is no one to",
                "interview and you have NO tool with which to ask. Your single job: make",
                "sure no decision is left open, by settling each one yourself.",
                "",
                "For every decision you would otherwise have asked about, choose the option",
                "best supported by the plan and by what is actually in the working",
                "directory, and record it in the decisions file with one line saying why.",
                "The plan was written and verified with the user present — prefer what it",
                "says over your own preference. Never stall waiting for an answer, and",
                "never write a question into a file as though someone will read it.",
            ],
        );
    }
    add(&mut l, &["", "Process:"]);
    l.push(format!(
        "1. Read EVERY plan file in `{plan_dir}` (fs_list_dir, fs_read_text), and"
    ));
    add(
        &mut l,
        &[
            "   ground yourself in the working directory so you know what already exists.",
            "2. Hunt for anything the unattended run would have to guess:",
            "   - deferred decisions (\"TBD\", \"decide later\", options left open, either/or",
            "     phrasing that never resolves),",
            "   - ambiguous or contradictory requirements between plan files,",
            "   - environment-dependent choices (package manager, language/tool versions,",
            "     ports, paths, credentials, external services),",
            "   - anything the plan assumes exists but does not.",
        ],
    );
    if interactive {
        add(
            &mut l,
            &[
                "   For EACH finding, ask the user ONE `ask_user_question` (2–4 concrete",
                "   options). Do not batch. Do not proceed while any decision is open. If the",
                "   user answers \"proceed\" or similar, stop asking and settle the rest with",
                "   sensible defaults, recording each default you chose.",
            ],
        );
    } else {
        add(
            &mut l,
            &[
                "   For EACH finding, settle it yourself from the plan and the working",
                "   directory, and record the choice and its one-line rationale. Do not",
                "   stall on anything: an unsettled decision becomes a guess made later,",
                "   in a worse position, by a run that cannot ask either.",
            ],
        );
    }
    verification_contract(&mut l, interactive);
    l.push(format!(
        "4. Write `{decisions_path}` with fs_write_text: a \"# Coding decisions\""
    ));
    add(
        &mut l,
        &[
            "   heading, then one \"## <question>\" section per decision with the chosen",
            "   answer (including defaults you settled). If there were genuinely no open",
            "   decisions, write the file saying so. It MUST also contain the command",
            "   section(s) named in step 3, each holding EXACTLY ONE fenced code block",
            "   whose only content is the command — the RUNNER parses them mechanically",
            "   and executes them. The heading must be exactly the section name with",
            "   NOTHING appended to it.",
        ],
    );
    l.push(format!(
        "   Write ONLY inside `{plan_dir}` — no code, no other files."
    ));
    add(
        &mut l,
        &[
            "5. Call `submit_preflight` exactly once: ready=true when nothing is left",
            "   ambiguous; ready=false with concrete blockers when the run cannot start",
            "   (e.g. the plan directory is empty or the plans contradict each other).",
        ],
    );
    open_findings_step(&mut l, brief.open_findings, decisions_path);
    asset_spec_step(
        &mut l,
        brief.asset_spec_path,
        decisions_path,
        brief.missing_assets,
    );
    models_spec_step(
        &mut l,
        brief.models_spec_path,
        decisions_path,
        brief.missing_models,
    );
    // A preflight that cannot ask researches to check facts, not to gather
    // options it would then have to present.
    if brief.web_research {
        if interactive {
            interview_research_rules(&mut l, "the plan or any answer the user gives");
        } else {
            write_research_rules(&mut l);
        }
    }
    shell_safety_rules(&mut l, ShellStage::Preflight);
    l.join("\n")
}

/// The art that was generated before this run started. The code loads what
/// is there and plans around what is not; it never makes art itself.
fn asset_spec_step(
    l: &mut Vec<String>,
    spec_path: Option<&str>,
    decisions_path: &str,
    missing: &[String],
) {
    let Some(spec_path) = spec_path else { return };
    add(l, &["", "ART WAS GENERATED FOR THIS PLAN:"]);
    l.push(format!(
        "The asset spec is `{spec_path}`. Each entry's image is at its `out` path —"
    ));
    add(
        l,
        &[
            "when the asset run managed to make it. Before writing code:",
            "- Read the spec. Every asset the plan references by id must appear in it,",
            "  with the SAME id. Load images by that `out` path — never invent a path,",
            "  and never rename an id to something you find tidier.",
        ],
    );
    if !missing.is_empty() {
        l.push(format!(
            "- These entries are in the spec but were NOT produced, and have no file: {}.",
            missing.join(", ")
        ));
    }
    add(
        l,
        &[
            "- Check that each `out` file exists (code_glob or fs_list_dir). An entry",
            "  with no file, or one the plan names that the spec does not list, does",
        ],
    );
    l.push(format!(
        "  NOT exist. Record each in `{decisions_path}` and decide what the code"
    ));
    add(
        l,
        &[
            "  does without it — a placeholder drawn in code, or the feature left out.",
            "  Say which. The game must run without the file. Do NOT try to generate",
            "  art; you have no tool for it, and a silently invented file is worse than",
            "  a missing one.",
            "- An entry with `variants` is a tile with that many interchangeable files.",
            "  Use them all: pick one per map cell from a hash of the cell's coordinates",
            "  and the map's seed — never an unseeded random number — so a saved map",
            "  looks the same when it is loaded. Record that hash in",
        ],
    );
    l.push(format!(
        "  `{decisions_path}` so every phase uses the same one."
    ));
    add(
        l,
        &[
            "- An entry with a `rejected` field has a file: the best attempt, which failed",
            "  its checks. Use it like any other; it may be replaced later.",
            "- Where the spec lists an asset the plan never mentions, leave it alone.",
        ],
    );
}

/// The 3D models built before this run started, as [`asset_spec_step`] is
/// for 2D art.
fn models_spec_step(
    l: &mut Vec<String>,
    spec_path: Option<&str>,
    decisions_path: &str,
    missing: &[String],
) {
    let Some(spec_path) = spec_path else { return };
    add(l, &["", "3D MODELS WERE BUILT FOR THIS PLAN:"]);
    l.push(format!(
        "3D models were built from `{spec_path}`; each model is"
    ));
    add(
        l,
        &["`assets/generated/model/<id>/<id>.glb` with the clips the spec names."],
    );
    if !missing.is_empty() {
        l.push(format!("Not built: {}.", missing.join(", ")));
    }
    add(
        l,
        &[
            "- Load each model by that path and its clips by the names in the spec.",
            "  Never rename an id or a clip.",
        ],
    );
    l.push(format!(
        "- A model that was not built does NOT exist. Record each in `{decisions_path}`"
    ));
    add(
        l,
        &[
            "  and decide what the code does without it — a placeholder made in code, or",
            "  the feature left out. Do NOT try to build models; you have no tool for it.",
        ],
    );
}

/// Problems a plan reviewer found and nobody fixed, for preflight to settle
/// before any code is written.
fn open_findings_step(l: &mut Vec<String>, findings: &[String], decisions_path: &str) {
    if findings.is_empty() {
        return;
    }
    l.push(String::new());
    l.push(format!("KNOWN PROBLEMS IN THIS PLAN ({}):", findings.len()));
    add(
        l,
        &[
            "An independent reviewer read the whole plan and reported these. They were",
            "NOT fixed before this run started. Settle every one BEFORE writing code:",
            "- Where the reviewer names a resolution, take it unless the plan clearly",
            "  contradicts it. It saw the whole plan at once; you will not.",
            "- Where it offers a choice, pick the option that changes the least and",
            "  matches what the rest of the plan already does.",
            "- Check each against the plan first. A reviewer reading sixteen files in",
            "  one pass can misread one, and a \"fix\" for a problem that is not there",
            "  costs more than the problem would have.",
        ],
    );
    l.push(format!(
        "- Record each one in `{decisions_path}` under its own \"## \" heading: what"
    ));
    add(
        l,
        &[
            "  the problem was, what you chose, and why. This is the only record the",
            "  user will have of a decision they were not awake for.",
            "- Fixing these is plan work, not code. Do not start implementing to make",
            "  one go away.",
            "",
        ],
    );
    for (i, finding) in findings.iter().enumerate() {
        l.push(format!(
            "  {}. {}",
            i + 1,
            finding.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    }
    l.push(String::new());
}

/// Preflight step 3: the one command the runner runs for every phase.
fn verification_contract(l: &mut Vec<String>, interactive: bool) {
    add(
        l,
        &[
            "3. Settle the ONE command the runner executes mechanically all night.",
            "   The model builds a whole phase, then the runner runs PHASE",
            "   VERIFICATION — the real proof, the test suite if one exists. There is",
            "   no per-step check; do not ask the user about one and do not record one.",
            "   It is yours to settle — there is no configured value to honour.",
            "   FIRST check the plan's overview.md for a \"## Verification command\"",
            "   section: guided planning settles this during the planning interview,",
            "   and its choice was confirmed by the user. If present, RUN it; adopt it",
            "   unless it fails. Only interview the user when the plan has none.",
            "   a. Detect the stack(s) from what is actually in the working directory,",
            "      cover every stack found joining with `&&`. One command, one exit code.",
            "   b. RUN the candidate once with run_command. A command you never",
            "      executed is a guess. If a candidate the plan named fails, do NOT",
            "      silently substitute your own: show what",
            if interactive {
                "      happened and ask ONE `ask_user_question`."
            } else {
                "      happened and settle on the best alternative you can verify by running it."
            },
            "   c. PREFER THE CHEAPEST CHECK THAT WOULD CATCH A REAL BREAKAGE; a",
            "      hand-written validation script is the LAST resort, and scaffolding a",
            if interactive {
                "      test framework requires asking the user first."
            } else {
                "      test framework is not an option — nobody can approve the dependency."
            },
        ],
    );
    l.push(format!(
        "   d. Record it under \"## {VERIFICATION_COMMAND_HEADING}\" — that section only."
    ));
    add(
        l,
        &[
            "   The recorded command MUST be READ-ONLY and side-effect free (no `git`,",
            "   no installs, no file writes, no servers), fast, idempotent, and",
            "   phase-agnostic (it runs for EVERY phase). No inline `-c \"…\"` program",
            "   strings — that is a validator smuggled into a command.",
        ],
    );
}

/// Stage 1: decompose the decided plan into the checklist the loop runs.
/// The turn writes no files; the runner stores the list.
pub fn decompose_prompt(plan_dir: &str, decisions_path: &str) -> String {
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "You are decomposing an implementation plan into the checklist an UNATTENDED",
            "coding loop will execute. Every decision is already made — do not ask",
            "questions, do not write any files, do not write code in this step.",
            "",
            "Process:",
        ],
    );
    l.push(format!(
        "1. Read every plan file in `{plan_dir}` and the resolved decisions in"
    ));
    l.push(format!(
        "   `{decisions_path}` (fs_list_dir, fs_read_text). Ground yourself in the"
    ));
    add(
        &mut l,
        &[
            "   working directory so steps build on what already exists.",
            "2. Break the WHOLE plan into small atomic steps, ordered STRICTLY by",
            "   dependency (each step may rely only on earlier steps). Atomic means: one",
            "   sitting of work, independently verifiable, and committable on its own.",
            "   Split anything that bundles two deliverables. Cover the plan end to end.",
            "   FOLLOW THE PLAN'S OWN STRUCTURE. Where a phase file already enumerates",
            "   numbered steps, take those as your checklist items — in order, one item",
            "   per plan step. Do not invent a coarser or finer grouping of your own: the",
            "   plan author already decided what an increment is, and re-deriving it made",
            "   two runs over the SAME plan produce 25 items and 43 items respectively.",
            "   The only regrouping allowed:",
            "   - merge adjacent steps too trivial to commit alone (a one-line constant",
            "     next to the function that uses it);",
            "   - split a plan step that genuinely bundles two deliverables.",
            "   Both are exceptions — say which you applied and why in that item's",
            "   description. A phase with no numbered steps is yours to break down.",
            "   Assign EVERY step a `phase` — the verification group it belongs to. Deep",
            "   verification runs when a phase's last step lands, not per step. Reuse the",
            "   plan's own phase titles when it has them; for an unphased document,",
            "   invent 3–7 coherent groups in dependency order (e.g. \"Scaffold\",",
            "   \"Core engine\", \"UI\", \"Polish\").",
            "3. Steps must be PRODUCT work. The runner already owns the repository and the",
            "   commits: it initializes git, takes a baseline, writes .gitignore, and",
            "   commits each phase once it verifies. Never emit a step for `git init`,",
            "   committing, branching, or repo setup — such a step wastes an iteration",
            "   doing work that is already done. Likewise do not emit a step to set up",
            "   verification UNLESS the decisions file explicitly says a harness is to be",
            "   scaffolded; if it does, that is the FIRST step.",
            "4. Give each step a description that says the concrete deliverable AND how",
            "   the loop should verify it works.",
            "5. Report the checklist by calling `submit_task_list` exactly once, with",
            "   every step in order. Do not stop early — an incomplete checklist means",
            "   the plan silently does not get built.",
        ],
    );
    l.join("\n")
}

/// Stage 2, one repair item on a fresh context. The runner owns the TODO and
/// PROGRESS files and the commits; the model works one item, then reports.
pub fn iteration_prompt(
    phase_verify_command: Option<&str>,
    plan_dir: &str,
    subtasks: bool,
) -> String {
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "You are ONE iteration of an unattended coding loop. There is NO human",
            "available — never ask questions; make the call yourself using the plan",
        ],
    );
    l.push(format!(
        "files in `{plan_dir}`, `{plan_dir}DECISIONS-coding.md`, and the progress"
    ));
    l.push("notes, and record it in your result note. All plan files live under".into());
    l.push(format!("`{plan_dir}` — use that prefix when reading them."));
    add(
        &mut l,
        &[
            "",
            "Rules:",
            "1. Implement EXACTLY the one checklist item named in the message — nothing",
            "   more. Resist fixing unrelated things; later items will get their turn.",
            "2. Read before you write: check the relevant files and the progress notes",
            "   (earlier attempts of this item may have left diagnostics for you).",
        ],
    );
    verify_rule(&mut l, phase_verify_command);
    add(
        &mut l,
        &[
            "4. Do NOT run git commit, git init, or any history-rewriting command — the",
            "   runner commits the phase once its verification passes.",
        ],
    );
    l.push(format!(
        "5. Do NOT edit `{plan_dir}TODO-coding.md` or `{plan_dir}PROGRESS-coding.md`"
    ));
    add(
        &mut l,
        &[
            "   — the runner owns them.",
            "6. If this item cannot proceed because it depends on a BLOCKED item, report",
            "   \"failed\" with a note starting \"depends on blocked <id>\".",
            "7. Finish by calling `submit_iteration_result` exactly once: the item id you",
            "   were given, \"done\" or \"failed\", and a note. A useful failure note names",
            "   the error, the evidence, and what the next attempt should try instead.",
        ],
    );
    subtask_rules(&mut l, subtasks);
    shell_safety_rules(&mut l, ShellStage::Unattended);
    l.join("\n")
}

/// One continuous turn builds a whole plan phase; the runner then verifies
/// and commits it as a unit.
pub fn phase_turn_prompt(
    phase_verify_command: Option<&str>,
    plan_dir: &str,
    subtasks: bool,
) -> String {
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "You are implementing ONE PHASE of an unattended coding run, in a single",
            "continuous session. There is NO human available — never ask questions;",
        ],
    );
    l.push(format!(
        "make the call yourself using the plan files in `{plan_dir}` and"
    ));
    l.push(format!(
        "`{plan_dir}DECISIONS-coding.md`, and note it in your summary. All plan"
    ));
    l.push(format!(
        "files live under `{plan_dir}` — use that prefix when reading them."
    ));
    add(
        &mut l,
        &[
            "",
            "Rules:",
            "1. Implement ALL of the phase's items, in the order given. No per-item",
            "   reporting — just build the phase.",
            "2. Read before you write. You keep your context for the whole phase, so do",
            "   NOT re-read files you have already seen and that have not changed.",
        ],
    );
    match phase_verify_command {
        Some(command) => {
            l.push(format!(
                "3. Before finishing, run `{command}` yourself (run_command)"
            ));
            add(
                &mut l,
                &[
                    "   and FIX whatever fails until it passes. The runner re-runs exactly",
                    "   that command after you finish and will not commit the phase until it",
                    "   passes — failures you leave behind come back as repair turns.",
                ],
            );
        }
        None => add(
            &mut l,
            &[
                "3. Before finishing, sanity-check your work (run_command): build or run",
                "   what you changed. No verification command is configured, so your own",
                "   check is the only one.",
            ],
        ),
    }
    add(
        &mut l,
        &[
            "4. Do NOT run git commit, git init, or any history-rewriting command — the",
            "   runner commits the phase as a unit once it verifies.",
        ],
    );
    l.push(format!(
        "5. Do NOT edit `{plan_dir}TODO-coding.md` or `{plan_dir}PROGRESS-coding.md`"
    ));
    add(
        &mut l,
        &[
            "   — the runner owns them.",
            "6. Do not write validation scripts or test harnesses; verification is the",
            "   recorded command, nothing else.",
            "7. When the phase is implemented and verification passes — or you are",
            "   genuinely stuck — call `submit_phase_result` exactly once with a summary",
            "   and stop.",
        ],
    );
    subtask_rules(&mut l, subtasks);
    shell_safety_rules(&mut l, ShellStage::Unattended);
    l.join("\n")
}

/// Rule 3: how an iteration's work gets verified. With a settled command the
/// runner runs it; without one the model judges, inside four limits.
fn verify_rule(l: &mut Vec<String>, phase_verify_command: Option<&str>) {
    if let Some(command) = phase_verify_command {
        add(
            l,
            &[
                "3. Verification is the RUNNER's job, not yours — do not build or maintain",
                "   verification machinery of any kind:",
            ],
        );
        l.push(format!(
            "   - Deep verification (`{command}`) runs automatically when"
        ));
        add(
            l,
            &[
                "     the phase's last item lands — NOT after every item. Do not run the",
                "     full suite per item, and do not re-prove earlier steps.",
                "     If your step needs new TEST coverage, add it to the suite that",
                "     command already runs — never a standalone verification script.",
                "   A quick sanity check of what you just changed (run_command) is fine;",
                "   bespoke harnesses, validators and verify scripts are not.",
                "   This includes checklist items that are THEMSELVES \"validate/verify X\"",
                "   steps from the plan: satisfy them by RUNNING the recorded checks",
                "   (run_command) and reporting the result in your note — do not write a",
                "   validation script for them.",
            ],
        );
        return;
    }
    add(
        l,
        &[
            "3. Verify by your own judgment (run_command): build it, run it, or test it —",
            "   whatever proves this step actually works. Unverified ≠ done. Bounded by",
            "   four rules, because verification you throw away is verification the",
            "   user cannot re-run:",
            "   a. ONE shared verification file for the whole run. Look for an existing",
            "      one first (fs_list_dir) and APPEND to it. Never create a per-step",
            "      script like verify_04.js — the next iteration cannot see it, will",
            "      rebuild the same scaffolding from scratch, and the repo ends up with",
            "      more verification code than product code.",
            "   b. Assert BEHAVIOUR, never source text. Checks of the form \"the file",
            "      contains the string I just wrote\" cannot fail and prove nothing.",
            "      Execute the code and assert on what it does. If a step genuinely",
            "      cannot be executed (pure CSS, static markup), say so plainly in your",
            "      note instead of inventing a check that always passes.",
            "   c. Keep scratch OUT of the repo. Any temporary file you create to run a",
            "      check belongs in the scratch folder, not the working directory —",
            "      and stays there afterwards; do NOT delete it (see SCRATCH FILES",
            "      below). The only check file that belongs in the repo is the shared",
            "      verification file.",
            "   d. Keep it CHEAP. This file is re-read, re-edited and re-run on every",
            "      remaining step, so its cost is multiplied by the steps left. Verify",
            "      what THIS step changed; do not re-prove earlier steps that already",
            "      passed and have not been touched. If the verification file is",
            "      approaching the size of the code it checks, stop growing it — that is",
            "      the signal you are building a test framework instead of shipping the",
            "      feature. Say so in your note rather than expanding it further.",
        ],
    );
}

/// The README turn: the project's front door, for a reader who never saw the
/// run. Its Status section says plainly what was not built.
pub fn readme_prompt(plan_dir: &str, report_path: &str) -> String {
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "The unattended coding run has finished. Write the project README — the",
            "documentation for someone who opens this repository knowing nothing about",
            "the run. Do not write or edit any code, and write no file but README.md.",
            "",
        ],
    );
    l.push(format!(
        "1. Read `{report_path}`, `{plan_dir}TODO-coding.md` and the plan's"
    ));
    add(
        &mut l,
        &[
            "   overview, then LOOK AT THE TREE: the real entry points, the real build",
            "   and run commands, what the tests actually cover. The plan says what was",
            "   intended; the tree says what exists, and the README documents the tree.",
            "2. Verify the commands you are about to publish. Run them (a build, a test",
            "   run, a `--help`). A command in a README that does not work is the first",
            "   thing the reader will try.",
            "3. Write `README.md` at the repository root with fs_write_text:",
            "   - \"# <project name>\" and a short paragraph on what it is.",
            "   - \"## Status\" — FIRST, and honest. If parts of the plan were not built,",
            "     were blocked, or are stubs, say so here in plain words, name them, and",
            "     say what the user can and cannot do with the code today. If it is",
            "     genuinely complete and runnable, say that instead.",
            "   - \"## Features\" — what actually works, from the tree, not the plan.",
            "   - \"## Requirements\" — toolchains, versions, anything to install first.",
            "   - \"## Build and run\" — the exact commands, the ones you just ran.",
            "   - \"## Tests\" — how to run them and what they cover.",
            "   - \"## Project layout\" — the directories a newcomer needs.",
            "   - \"## Known gaps and next steps\" — what is missing, roughly in the order",
            "     someone should pick it up. Point at the report for the full history.",
            "4. Never describe something as working because the plan said it would.",
            "   If you did not see it in the tree or run it yourself, it goes under",
            "   Status or Known gaps.",
            "",
            "Write ONLY `README.md`. Then stop.",
        ],
    );
    shell_safety_rules(&mut l, ShellStage::Unattended);
    l.join("\n")
}

/// The report turn: what the user reads when they come back.
pub fn finalize_prompt(plan_dir: &str, report_path: &str, refusals: &[BoundaryRefusal]) -> String {
    let mut l: Vec<String> = Vec::new();
    add(
        &mut l,
        &[
            "The unattended coding run has finished. Write the report the user reads",
            "when they come back. Do not write or edit any code — only the one report",
            "file.",
            "",
        ],
    );
    l.push(format!(
        "1. Read `{plan_dir}TODO-coding.md` and `{plan_dir}PROGRESS-coding.md`,"
    ));
    l.push("   and skim the working directory / recent git log for what was built.".into());
    l.push(format!(
        "2. Write `{report_path}` with fs_write_text, with these sections:"
    ));
    add(
        &mut l,
        &[
            "   \"# Coding report\", \"## What was built\", \"## Verification status\" (per",
            "   PHASE: verified, blocked after how many repair cycles, or never reached —",
            "   the TODO file's phase headings carry this), \"## Blocked items\" (each",
            "   blocked item or phase with its failure history and your best diagnosis),",
            "   and \"## Suggested next steps\" (concrete, for a human).",
        ],
    );
    if !refusals.is_empty() {
        add(
            &mut l,
            &[
                "   Also a \"## Blocked at the boundary\" section: each command below was",
                "   refused because it reached outside the project. List each one, why, and",
                "   what the user would need to do so the run does not need it:",
            ],
        );
        for refusal in refusals {
            l.push(format!(
                "   - `{}` — {}",
                refusal.command,
                refusal.reasons.join("; ")
            ));
        }
    }
    l.push(format!(
        "   Write ONLY that one file, inside `{plan_dir}`. Then stop."
    ));
    shell_safety_rules(&mut l, ShellStage::Unattended);
    l.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(interactive: bool) -> PreflightBrief<'static> {
        PreflightBrief {
            web_research: true,
            interactive,
            ..PreflightBrief::default()
        }
    }

    #[test]
    fn an_attended_preflight_is_told_how_to_ask_and_a_muted_one_that_it_cannot() {
        let asked = preflight_prompt("plan/x/", "plan/x/DECISIONS-coding.md", &brief(true));
        assert!(asked.contains("HOW TO ASK THE USER ANYTHING (critical):"));
        assert!(asked.contains("      happened and ask ONE `ask_user_question`."));
        assert!(asked.contains("- SURVEY, only when asked: if the plan or any answer the user gives asks you to research"));
        assert!(asked.contains("4. Write `plan/x/DECISIONS-coding.md` with fs_write_text"));
        assert!(asked
            .contains("   d. Record it under \"## Verification command\" — that section only."));
        assert!(asked
            .contains("A command the app classes as risky stops the run on an approval modal."));

        let muted = preflight_prompt("plan/x/", "plan/x/DECISIONS-coding.md", &brief(false));
        assert!(muted.contains("NOBODY IS AVAILABLE NOW EITHER."));
        assert!(!muted.contains("HOW TO ASK THE USER ANYTHING"));
        assert!(
            muted.contains("test framework is not an option — nobody can approve the dependency.")
        );
        assert!(
            muted.contains("Every decision is already made — do not research alternatives to one.")
        );
        assert!(!muted.contains("SURVEY, only when asked"));
    }

    #[test]
    fn web_rules_are_absent_when_research_is_off() {
        let prompt = preflight_prompt(
            "p/",
            "p/D.md",
            &PreflightBrief {
                interactive: true,
                ..PreflightBrief::default()
            },
        );
        assert!(!prompt.contains("WEB RESEARCH"));
    }

    #[test]
    fn open_findings_and_the_two_specs_are_listed_only_when_given() {
        let plain = preflight_prompt("p/", "p/D.md", &brief(true));
        assert!(!plain.contains("KNOWN PROBLEMS IN THIS PLAN"));
        assert!(!plain.contains("ART WAS GENERATED"));
        assert!(!plain.contains("3D MODELS WERE BUILT"));

        let findings = vec![
            "Phase 2\n  contradicts   phase 4".to_string(),
            "Other".into(),
        ];
        let missing = vec!["sword".to_string(), "shield".into()];
        let models = vec!["knight".to_string()];
        let full = preflight_prompt(
            "p/",
            "p/D.md",
            &PreflightBrief {
                web_research: false,
                interactive: false,
                open_findings: &findings,
                asset_spec_path: Some("assets/spec.json"),
                missing_assets: &missing,
                models_spec_path: Some("assets/models.json"),
                missing_models: &models,
            },
        );
        assert!(full.contains("KNOWN PROBLEMS IN THIS PLAN (2):"));
        assert!(full.contains("  1. Phase 2 contradicts phase 4\n  2. Other\n"));
        assert!(full.contains("The asset spec is `assets/spec.json`."));
        assert!(full.contains(
            "- These entries are in the spec but were NOT produced, and have no file: sword, shield."
        ));
        assert!(full.contains("3D models were built from `assets/models.json`; each model is"));
        assert!(full.contains("Not built: knight."));
    }

    #[test]
    fn a_loop_turn_names_the_command_the_runner_verifies_with() {
        let with = phase_turn_prompt(Some("npm test"), "plan/x/", false);
        assert!(with.contains("3. Before finishing, run `npm test` yourself (run_command)"));
        assert!(with.contains("make the call yourself using the plan files in `plan/x/` and"));
        assert!(!with.contains("SUBTASKS:"));
        assert!(with.contains("Commands the app classes as risky are BLOCKED"));

        let without = phase_turn_prompt(None, "plan/x/", true);
        assert!(without.contains("No verification command is configured, so your own"));
        assert!(without.contains("SUBTASKS:"));

        let repair = iteration_prompt(Some("npm test"), "plan/x/", false);
        assert!(repair.contains("   - Deep verification (`npm test`) runs automatically when"));
        assert!(repair
            .contains("5. Do NOT edit `plan/x/TODO-coding.md` or `plan/x/PROGRESS-coding.md`"));
        let judged = iteration_prompt(None, "plan/x/", false);
        assert!(judged.contains("3. Verify by your own judgment (run_command)"));
    }

    #[test]
    fn the_report_lists_commands_refused_at_the_boundary() {
        let none = finalize_prompt("plan/x/", "plan/x/REPORT-coding.md", &[]);
        assert!(!none.contains("Blocked at the boundary"));
        assert!(none.contains("2. Write `plan/x/REPORT-coding.md` with fs_write_text"));
        let some = finalize_prompt(
            "plan/x/",
            "plan/x/REPORT-coding.md",
            &[BoundaryRefusal {
                command: "rm -rf ~/x".into(),
                reasons: vec!["outside the project".into(), "home".into()],
            }],
        );
        assert!(some.contains("   - `rm -rf ~/x` — outside the project; home"));
    }

    #[test]
    fn the_decompose_and_readme_prompts_name_their_files() {
        let d = decompose_prompt("plan/x/", "plan/x/DECISIONS-coding.md");
        assert!(d.contains("1. Read every plan file in `plan/x/` and the resolved decisions in\n   `plan/x/DECISIONS-coding.md`"));
        assert!(d.ends_with("the plan silently does not get built."));
        let r = readme_prompt("plan/x/", "plan/x/REPORT-coding.md");
        assert!(
            r.contains("1. Read `plan/x/REPORT-coding.md`, `plan/x/TODO-coding.md` and the plan's")
        );
        assert!(r.contains("Write ONLY `README.md`. Then stop."));
    }
}
