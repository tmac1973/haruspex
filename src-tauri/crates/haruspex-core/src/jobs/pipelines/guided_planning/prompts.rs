//! The system prompts of guided planning's turns, and its outline tool.
//!
//! The long ones are the files in `prompts/`, which are the output of the
//! prompt functions in `src/lib/agent/jobs/types/guided-planning/pipeline.ts`
//! with `{{NAME}}` where an argument went. Two places differ from the
//! TypeScript text, because the tools here differ: `ask_user_question` takes
//! its options as strings and its several-answers flag is `multi_select`, and
//! `fs_write_text` has no `overwrite` argument.

use serde_json::json;

use crate::tools::ToolDefinition;

use super::skill::{interview_section, outline_requirements_section, PlanningSkill};

/// The tool an outline turn must end with. It is not in the registry: the
/// agent loop records the call and the pipeline reads its arguments.
pub const SUBMIT_PLAN_OUTLINE_TOOL: &str = "submit_plan_outline";

const OVERVIEW: &str = include_str!("prompts/overview.txt");
const OVERVIEW_ONLY: &str = include_str!("prompts/overview_only.txt");
const OUTLINE: &str = include_str!("prompts/outline.txt");
const PHASE_WRITE: &str = include_str!("prompts/phase_write.txt");
const VERIFIER: &str = include_str!("prompts/verifier.txt");
const PLAN_REVISE: &str = include_str!("prompts/plan_revise.txt");
const INTERVIEW_RESEARCH_RULES: &str = include_str!("prompts/interview_research_rules.txt");
const WRITE_RESEARCH_RULES: &str = include_str!("prompts/write_research_rules.txt");

const OVERVIEW_BLOCK: &str = "\n\n--- OVERVIEW (";

fn fill(template: &str, out_dir: &str, overview_path: &str) -> String {
    template
        .trim_end_matches('\n')
        .replace("{{OUT_DIR}}", out_dir)
        .replace("{{OVERVIEW_PATH}}", overview_path)
}

/// `section` on the end of `prompt`, on its own line, when there is one.
fn with_section(mut prompt: String, section: String) -> String {
    if !section.is_empty() {
        prompt.push('\n');
        prompt.push_str(&section);
    }
    prompt
}

/// The web rules of an interview turn, to go after a prompt. They start with
/// a blank line.
fn interview_research_rules(asked_in: &str) -> String {
    format!(
        "\n{}",
        INTERVIEW_RESEARCH_RULES
            .trim_end_matches('\n')
            .replace("{{ASKED_IN}}", asked_in)
    )
}

fn write_research_rules() -> String {
    format!("\n{}", WRITE_RESEARCH_RULES.trim_end_matches('\n'))
}

pub fn overview_stage(
    out_dir: &str,
    overview_path: &str,
    web_research: bool,
    overview_only: bool,
    skill: Option<&PlanningSkill>,
) -> String {
    let template = if overview_only {
        OVERVIEW_ONLY
    } else {
        OVERVIEW
    };
    let mut prompt = fill(template, out_dir, overview_path);
    if web_research {
        prompt.push_str(&interview_research_rules(
            "the project description or any answer the user gives",
        ));
    }
    with_section(prompt, skill.map(interview_section).unwrap_or_default())
}

pub fn overview_revise(out_dir: &str, overview_path: &str, web_research: bool) -> String {
    let mut prompt = format!(
        "You are revising the project overview you already wrote. Planning only —\n\
         never write or edit code.\n\
         \n\
         1. Read the current overview with fs_read_text from `{overview_path}`.\n\
         2. Apply the change the user asked for (in the user message). Keep the rest\n   \
         of the overview intact, and keep the same section structure.\n\
         3. Write the updated overview back to `{overview_path}` with fs_write_text.\n   \
         Write ONLY inside `{out_dir}`.\n\
         4. Send a one-line summary of what you changed, then stop.\n\
         If you must clarify the request, ask ONE question with the `ask_user_question`\n\
         tool — never as plain text."
    );
    if web_research {
        prompt.push_str(&interview_research_rules("the change the user asked for"));
    }
    prompt
}

pub fn outline_stage(
    out_dir: &str,
    overview_path: &str,
    web_research: bool,
    skill: Option<&PlanningSkill>,
) -> String {
    let mut prompt = fill(OUTLINE, out_dir, overview_path);
    if web_research {
        prompt.push_str(&interview_research_rules(
            "the overview or any answer the user gives",
        ));
    }
    with_section(
        prompt,
        skill.map(outline_requirements_section).unwrap_or_default(),
    )
}

pub fn outline_revise(
    overview_path: &str,
    web_research: bool,
    skill: Option<&PlanningSkill>,
) -> String {
    let mut prompt = format!(
        "You are revising the implementation-plan OUTLINE. Planning only — write no\n\
         files, edit no code.\n\
         \n\
         1. Re-read the overview at `{overview_path}` if helpful.\n\
         2. Apply the change the user asked for, keeping STRICT dependency order and\n   \
         full end-to-end project coverage.\n\
         3. Call `submit_plan_outline` exactly once with the COMPLETE revised phase\n   \
         list — every phase, not just the ones that changed."
    );
    if web_research {
        prompt.push_str(&interview_research_rules("the change the user asked for"));
    }
    with_section(
        prompt,
        skill.map(outline_requirements_section).unwrap_or_default(),
    )
}

/// The prompt of a turn that writes one phase file. The overview's text rides
/// at the end, so the turn does not spend a tool round reading it.
pub fn phase_write(
    out_dir: &str,
    overview_path: &str,
    web_research: bool,
    overview_text: &str,
    use_git: bool,
) -> String {
    let mut template = PHASE_WRITE.to_string();
    if !use_git {
        template = template.replace("## Commit, ## Rollback.", "## Rollback.");
    }
    if web_research {
        template = template.replacen(
            OVERVIEW_BLOCK,
            &format!("\n{}{OVERVIEW_BLOCK}", write_research_rules()),
            1,
        );
    }
    // Last, so nothing in the overview is taken for a placeholder.
    fill(&template, out_dir, overview_path).replace("{{OVERVIEW_TEXT}}", overview_text)
}

/// The verifier's prompt. `requirements` is the planning skill's `## Plan
/// requirements`, when the run has one: a fifth kind of problem to look for.
pub fn verifier(
    out_dir: &str,
    overview_path: &str,
    overview_text: &str,
    requirements: Option<&str>,
) -> String {
    let mut template = VERIFIER.to_string();
    if let Some(req) = requirements {
        template = template
            .replacen("exactly four kinds", "exactly five kinds", 1)
            .replacen("those four kinds", "those five kinds", 1)
            .replacen(
                "\n\nYou write NOTHING to disk.",
                "\n   e. MISSING PLAN REQUIREMENT — a requirement under PLAN REQUIREMENTS\n      \
                 below that no phase file meets. Not a problem when the\n      \
                 overview's ## Decisions records the user choosing otherwise. Quote\n      \
                 the requirement and say which phase should meet it.\n\nYou write NOTHING to disk.",
                1,
            )
            .replacen(
                "\n\n--- OVERVIEW (",
                "\n\n--- PLAN REQUIREMENTS (from the planning skill the user chose) ---\n\
                 {{PLAN_REQUIREMENTS}}\n--- END PLAN REQUIREMENTS ---\n\n--- OVERVIEW (",
                1,
            );
        // Last but for the overview, so nothing in them is taken for a placeholder.
        template = fill(&template, out_dir, overview_path).replace("{{PLAN_REQUIREMENTS}}", req);
        return template.replace("{{OVERVIEW_TEXT}}", overview_text);
    }
    fill(&template, out_dir, overview_path).replace("{{OVERVIEW_TEXT}}", overview_text)
}

pub fn plan_revise(out_dir: &str, web_research: bool) -> String {
    let mut prompt = fill(PLAN_REVISE, out_dir, "");
    if web_research {
        prompt.push_str(&write_research_rules());
    }
    prompt
}

/// Told to every planning turn when this run will generate art: where the
/// files will be, so the plan loads them rather than drawing art in code.
pub fn generated_art_note() -> String {
    [
        "ART IS GENERATED FOR THIS PLAN. Once the plan is finished, an asset run makes",
        "the project's art as PNG files BEFORE any code is written:",
        "- `assets/generated/sprite/<id>.png`: characters, enemies, items, effects",
        "  (transparent background);",
        "- `assets/generated/texture/<id>.png`: ground and walls (tiles seamlessly);",
        "- `assets/generated/icon/<id>.png`: small UI symbols.",
        "`<id>` is the content id the plan uses for that thing: lowercase letters,",
        "digits and underscores. The code must load these files by these paths,",
        "scaled to the tile size when loaded, and must not draw art in code, plan",
        "placeholder art, or fall back silently when a file is missing. This is",
        "decided: do NOT ask the user where the art comes from, or how its files are",
        "named or laid out. DO settle the pixel size the art is drawn at (for",
        "example 32 px) and state it in the overview.",
    ]
    .join("\n")
}

/// The asset stage's system prompt: list the images a finished plan needs.
pub fn asset_spec(out_dir: &str, spec_path: &str) -> String {
    use crate::jobs::specs::assets::{KIND_RULE, SUBMIT_PLAN_ASSET_SPEC_TOOL, TRANSITION_RULE};
    let mut lines: Vec<String> = [
        "You are listing the images a finished plan needs, so they can be generated",
        "BEFORE any code is written.",
        "",
        "Process:",
    ]
    .iter()
    .map(|l| l.to_string())
    .collect();
    lines.push(format!(
        "1. Read EVERY file in `{out_dir}` (fs_list_dir, fs_read_text) — the overview"
    ));
    lines.extend(
        [
            "   and every phase file. Ground yourself in the working directory too, so you",
            "   do not list art the project already has.",
            "2. Decide ONE shared style for the whole set, and keep it SHORT — one line,",
            "   at most about 25 words. It is prepended to the style anchor and appended to",
            "   every asset prompt, and the image model reads only the first 77 tokens of",
            "   anything it is given: a long style pushes the actual subject out of that",
            "   window and the model renders the style with nothing in it. Describe the",
            "   medium, the line weight and how saturated the colours are — never a",
            "   colour scheme (it tints every asset), the subject, the camera angle or",
            "   the lighting setup.",
            "3. List every image the PLAN actually calls for, and nothing it does not.",
            "   For each one:",
            "   - `id`: the content id the plan already uses for this thing, copied",
            "     EXACTLY. Lowercase letters, digits and underscores, starting with a",
            "     letter. If the plan names it `iron_sword`, the id is `iron_sword` — not",
            "     `ironSword`, not `iron-sword`, not `sword`. The code this plan produces",
            "     will load the file by this name, so an id you improved is a file",
            "     nothing opens. If the plan does not name an id for something it plainly",
            "     needs, coin one in that form and use it consistently.",
        ]
        .iter()
        .map(|l| l.to_string()),
    );
    lines.extend(KIND_RULE.iter().map(|l| l.to_string()));
    lines.extend(TRANSITION_RULE.iter().map(|l| l.to_string()));
    lines.extend(
        [
            "   - `prompt`: the SUBJECT only, with its own colours. The shared style is",
            "     added automatically, so repeating it here dilutes both. For a texture,",
            "     name the surface, not \"seamless\" or \"tiling\" — those draw a grid of tiles.",
            "   - `sheet` (sprites and icons): a short group name. Entries with the same",
            "     name are drawn together, up to nine at a time, at ONE scale and from ONE",
            "     view — so group things that belong side by side: items with items,",
            "     enemies with enemies. A coin beside a building comes out as a giant coin.",
            "   Also give `targetSize`, the pixel size the plan draws its tiles and sprites",
            "   at (e.g. 32), and `anchorSheet`, the one sheet that best shows the look of",
            "   the whole set — a spread, not four of one thing.",
            "4. If the plan needs no images at all, submit an empty entries list. That is",
            "   a real answer — inventing decorative art nobody asked for costs GPU hours",
            "   and puts files in the project that no code will ever reference.",
            "",
        ]
        .iter()
        .map(|l| l.to_string()),
    );
    lines.push(format!(
        "Call `{SUBMIT_PLAN_ASSET_SPEC_TOOL}` exactly once, at the end. Do not write"
    ));
    lines.push(format!(
        "any files yourself — the runner writes `{spec_path}` from what you submit."
    ));
    lines.join("\n")
}

/// Told to every planning turn when 3D models are built for the plan, as
/// [`generated_art_note`] is for 2D art.
pub fn models_note() -> String {
    [
        "3D MODELS ARE BUILT FOR THIS PLAN. Once the plan is finished, a 3D models run",
        "builds each model the plan needs, and animates the ones that move, BEFORE any",
        "code is written. Each is `assets/generated/model/<id>/<id>.glb`, with named",
        "pivots and the clips the spec gives; code loads them, it does not build them.",
        "`<id>` is the content id the plan uses for that thing: lowercase letters,",
        "digits and underscores. Name each model's clips (Idle, Walk, Attack) where",
        "the plan relies on them. This is decided: do NOT ask the user where the",
        "models come from or how their files are named.",
    ]
    .join("\n")
}

/// The models stage's system prompt: list the 3D models a finished plan needs.
pub fn plan_model_spec(out_dir: &str, spec_path: &str) -> String {
    use crate::jobs::specs::models::{MAX_ENTRIES, RIG_PARTS_LINES, SUBMIT_PLAN_MODEL_SPEC_TOOL};
    let mut lines: Vec<String> = vec![
        "You are listing the 3D models a finished plan needs, so they can be built".into(),
        "in code BEFORE any code for the game is written.".into(),
        String::new(),
        "Process:".into(),
        format!("1. Read EVERY file in `{out_dir}` (fs_list_dir, fs_read_text) — the overview"),
        "   and every phase file. Ground yourself in the working directory too, so you".into(),
        "   do not list models the project already has.".into(),
        "2. Decide one shared style line: polygon level, shading and palette feel,".into(),
        "   e.g. \"low-poly, flat colours, chunky proportions\". No subject.".into(),
        format!(
            "3. List every 3D model the PLAN calls for, and nothing it does not, at most {MAX_ENTRIES}."
        ),
        "   For each one:".into(),
        "   - id: the content id the plan already uses for this thing, copied".into(),
        "     EXACTLY. Lowercase letters, digits and underscores, starting with a".into(),
        "     letter. The code loads the file by this name, so an id you improved".into(),
        "     is a file nothing opens.".into(),
        "   - title: what it is, two or three words.".into(),
        "   - description: its shape, main parts and colours, in one or two sentences.".into(),
        "   - height_m: its overall height in metres, so the set shares one scale".into(),
        "     (a door is about 2, a person 1.8, a crate 0.6).".into(),
        "   - parts and clips only for a model that moves. parts are the pivot names".into(),
    ];
    lines.extend(RIG_PARTS_LINES.iter().map(|l| l.to_string()));
    lines.extend(
        [
            "   - clips: name, seconds (0.2 to 10), loop, and action (what happens). Use",
            "     the clip names the plan uses. Set airborne: true on a clip that leaves",
            "     the floor on purpose, unless its name already says so (Fly, Hover, Jump, Run).",
            "   - A static prop (crate, tree, rock) has no parts and no clips.",
            "4. If the plan needs no 3D models, submit an empty entries list.",
            "",
        ]
        .iter()
        .map(|l| l.to_string()),
    );
    lines.push(format!(
        "Call `{SUBMIT_PLAN_MODEL_SPEC_TOOL}` exactly once, at the end. Do not write"
    ));
    lines.push(format!(
        "any files yourself — the runner writes `{spec_path}` from what you submit."
    ));
    lines.join("\n")
}

/// `submit_plan_outline`, as `src/lib/agent/tools/planning.ts` declares it.
pub fn submit_plan_outline_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_PLAN_OUTLINE_TOOL,
        "Report the phased implementation plan OUTLINE as structured data. Call this \
         exactly once, at the end, after resolving every decision. List EVERY phase \
         needed to ship the project — do not stop early. Order phases strictly by \
         dependency: each phase may depend only on earlier phases, never a later one.",
        json!({
            "type": "object",
            "properties": {
                "phases": {
                    "type": "array",
                    "description": "Every phase of the plan, in dependency order. Cover the \
                                    whole project — a realistic plan usually has several \
                                    phases, not one.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description":
                                    "Two-digit position in dependency order, e.g. \"01\", \"02\"."
                            },
                            "title": { "type": "string", "description": "Short phase title." },
                            "depends_on": {
                                "type": "array",
                                "description": "Ids of earlier phases this depends on. Empty \
                                                for the first phase.",
                                "items": { "type": "string" }
                            },
                            "summary": {
                                "type": "string",
                                "description":
                                    "1–3 sentences describing what this phase delivers."
                            }
                        },
                        "required": ["id", "title", "summary"]
                    }
                }
            },
            "required": ["phases"]
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::checks::VERIFICATION_COMMAND_HEADING as HEADING_IN_PROMPTS;
    use super::*;

    const OUT: &str = "plan/app/";
    const PATH: &str = "plan/app/overview.md";

    fn all_prompts(web: bool) -> Vec<String> {
        vec![
            overview_stage(OUT, PATH, web, false, None),
            overview_stage(OUT, PATH, web, true, None),
            overview_revise(OUT, PATH, web),
            outline_stage(OUT, PATH, web, None),
            outline_revise(PATH, web, None),
            phase_write(OUT, PATH, web, "# App — Project Overview", true),
            verifier(OUT, PATH, "# App — Project Overview", None),
            plan_revise(OUT, web),
        ]
    }

    #[test]
    fn every_placeholder_is_filled() {
        for prompt in all_prompts(true).into_iter().chain(all_prompts(false)) {
            assert!(!prompt.contains("{{"), "{prompt}");
            assert!(!prompt.ends_with('\n'));
        }
    }

    #[test]
    fn web_rules_ride_on_every_turn_but_the_verifier_and_only_when_on() {
        for prompt in all_prompts(false) {
            assert!(!prompt.contains("WEB RESEARCH"), "{prompt}");
            assert!(!prompt.contains("web_search"));
        }
        let on = all_prompts(true);
        for (i, prompt) in on.iter().enumerate() {
            assert_eq!(
                prompt.contains("\n\nWEB RESEARCH (web_search"),
                i != 6,
                "{i}"
            );
        }
        // The interview turns may survey when asked; the write turns only check.
        assert!(on[0].contains("SURVEY, only when asked: if the project description or any"));
        assert!(on[2].contains("if the change the user asked for asks you"));
        assert!(on[5].contains("Every decision is already made — do not research"));
        assert!(!on[5].contains("SURVEY"));
        assert!(on[7].contains("Every decision is already made"));
    }

    #[test]
    fn the_phase_writer_gets_the_overview_after_its_rules() {
        let prompt = phase_write(OUT, PATH, true, "OVERVIEW BODY {{OUT_DIR}}", true);
        let rules = prompt.find("WEB RESEARCH").unwrap();
        let stop = prompt.find("Then stop.").unwrap();
        let block = prompt
            .find("--- OVERVIEW (plan/app/overview.md) ---")
            .unwrap();
        assert!(stop < rules && rules < block);
        assert!(prompt.ends_with("OVERVIEW BODY {{OUT_DIR}}\n--- END OVERVIEW ---"));
        assert!(prompt.contains("do NOT read it from disk"));
    }

    #[test]
    fn a_commit_section_is_asked_for_only_with_git() {
        let with = phase_write(OUT, PATH, false, "o", true);
        let without = phase_write(OUT, PATH, false, "o", false);
        assert!(with.contains("## Commit, ## Rollback."));
        assert!(!without.contains("## Commit"));
        assert!(without.contains("## Rollback. Resolve every decision"));
    }

    #[test]
    fn the_overview_prompt_names_the_file_the_section_and_how_to_ask() {
        let prompt = overview_stage(OUT, PATH, false, false, None);
        assert!(prompt.contains("Write the overview to `plan/app/overview.md`"));
        assert!(prompt.contains("Write ONLY inside `plan/app/`"));
        assert!(prompt.contains(&format!("then ## {HEADING_IN_PROMPTS} — ONE")));
        assert!(prompt.contains("PASS AT EVERY PHASE BOUNDARY"));
        assert!(prompt.contains("do not contradict the ## Constraints"));
        assert!(prompt.contains("an `options` array of short strings"));
        assert!(prompt.contains("`multi_select: true`"));
        assert!(prompt.contains("that is stage 2"));
        let only = overview_stage(OUT, PATH, false, true, None);
        assert!(only.contains("no stage 2 in this session"));
        assert!(only.contains("Do NOT\n   write a phased plan."));
    }

    #[test]
    fn the_outline_prompt_puts_a_new_test_suite_in_phase_one() {
        let prompt = outline_stage(OUT, PATH, false, None);
        assert!(prompt.contains("must be phase 01"));
        assert!(prompt.contains(&format!("\"## {HEADING_IN_PROMPTS}\"")));
        assert!(prompt.contains("calling `submit_plan_outline` exactly once"));
    }

    #[test]
    fn plans_specify_the_work_and_reviews_flag_code_written_into_them() {
        let write = phase_write(OUT, PATH, false, "o", true);
        assert!(write.contains("SPECIFY THE WORK — DO NOT WRITE IT:"));
        assert!(write.contains("No function bodies, no complete source file"));
        assert!(write.contains("written LATER, by the autonomous coding run"));
        assert!(write.contains("No\ninline `-c \"…\"` or `-e \"…\"` program strings, no heredocs"));
        assert!(write.contains("use fs_edit_text"));
        let revise = plan_revise(OUT, false);
        assert!(revise.contains("SPECIFY THE WORK — DO NOT WRITE IT:"));
        assert!(revise.contains("delete the code and put the contract in"));
        assert!(!revise.contains("overwrite"));
        let review = verifier(OUT, PATH, "o", None);
        assert!(review.contains("Look for exactly four kinds of problem"));
        assert!(review.contains("c. EMBEDDED IMPLEMENTATION CODE"));
        assert!(review.contains("d. CONTRADICTORY OR UNREACHABLE STEP"));
        assert!(review.contains("your ENTIRE reply must be exactly: PLAN OK"));
        assert!(!review.to_lowercase().contains("malformed"));
        assert!(review.contains("do NOT read it from disk"));
    }

    #[test]
    fn the_outline_tool_takes_the_phases_as_data() {
        let tool = serde_json::to_value(submit_plan_outline_tool()).unwrap();
        assert_eq!(tool["function"]["name"], SUBMIT_PLAN_OUTLINE_TOOL);
        let items = &tool["function"]["parameters"]["properties"]["phases"]["items"];
        assert_eq!(items["required"], json!(["id", "title", "summary"]));
    }

    fn game_skill() -> PlanningSkill {
        PlanningSkill {
            name: "web-game".into(),
            body: "# Web game\n\n## Questions\n\n- Engine?\n\n## Plan requirements\n\n- Tests in phase 01.".into(),
        }
    }

    #[test]
    fn a_planning_skill_rides_on_the_interview_and_the_outline() {
        let skill = game_skill();
        let overview = overview_stage(OUT, PATH, true, false, Some(&skill));
        assert!(
            overview.ends_with("- Tests in phase 01.\n</skill_content>"),
            "{overview}"
        );
        assert!(overview.find("WEB RESEARCH").unwrap() < overview.find("PLANNING SKILL").unwrap());
        for prompt in [
            outline_stage(OUT, PATH, false, Some(&skill)),
            outline_revise(PATH, false, Some(&skill)),
        ] {
            assert!(prompt.contains("\n\nPLAN REQUIREMENTS (from the \"web-game\" planning skill"));
            assert!(prompt.ends_with("- Tests in phase 01."), "{prompt}");
        }
    }

    #[test]
    fn plan_requirements_give_the_reviewer_a_fifth_kind() {
        let plain = verifier(OUT, PATH, "o", None);
        assert!(plain.contains("exactly four kinds") && !plain.contains("e. MISSING"));
        let review = verifier(
            OUT,
            PATH,
            "OVERVIEW {{OUT_DIR}}",
            Some("- Tests in phase 01."),
        );
        assert!(review.contains("exactly five kinds") && review.contains("those five kinds"));
        let e = review.find("   e. MISSING PLAN REQUIREMENT").unwrap();
        let nothing = review.find("You write NOTHING").unwrap();
        let req = review
            .find("--- PLAN REQUIREMENTS (from the planning skill the user chose) ---\n- Tests in phase 01.\n--- END PLAN REQUIREMENTS ---")
            .unwrap();
        let overview = review
            .find("--- OVERVIEW (plan/app/overview.md) ---")
            .unwrap();
        assert!(e < nothing && nothing < req && req < overview, "{review}");
        assert!(review.ends_with("OVERVIEW {{OUT_DIR}}\n--- END OVERVIEW ---"));
    }
}
