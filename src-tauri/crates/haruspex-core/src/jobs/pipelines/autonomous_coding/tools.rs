//! The tools each stage of a coding run is offered, and the four result
//! tools a turn reports through. The model reports by calling one; no
//! registry tool backs it, so the loop records the call and the pipeline
//! reads its arguments. The result tools mirror
//! `src/lib/agent/tools/coding.ts`.

use serde_json::json;

use crate::tools::ToolDefinition;

pub const SUBMIT_PREFLIGHT: &str = "submit_preflight";
pub const SUBMIT_TASK_LIST: &str = "submit_task_list";
pub const SUBMIT_PHASE_RESULT: &str = "submit_phase_result";
pub const SUBMIT_ITERATION_RESULT: &str = "submit_iteration_result";
/// The loop's own tool for getting back a result the context fit trimmed.
pub const RECALL_TOOL: &str = "recall_result";

pub const PREFLIGHT_TOOLS: &[&str] = &[
    "fs_read_text",
    "fs_list_dir",
    "fs_read_pdf",
    "code_grep",
    "code_glob",
    "fs_write_text",
    "run_command",
    RECALL_TOOL,
    "ask_user_question",
    SUBMIT_PREFLIGHT,
];

pub const DECOMPOSE_TOOLS: &[&str] = &[
    "fs_read_text",
    "fs_list_dir",
    "fs_read_pdf",
    "code_grep",
    "code_glob",
    RECALL_TOOL,
    SUBMIT_TASK_LIST,
];

/// What a coding turn works with. Each kind of turn adds its result tool.
/// `ask_user_question` is absent: after preflight the run cannot ask.
pub const CODING_TURN_TOOLS: &[&str] = &[
    "fs_read_text",
    "fs_list_dir",
    "fs_read_pdf",
    "fs_edit_text",
    "fs_write_text",
    "code_grep",
    "code_glob",
    "run_command",
    "web_search",
    "research_url",
    RECALL_TOOL,
];

/// What reads and stops the background commands a loop turn started. A turn
/// without them may start none.
pub const BACKGROUND_TOOLS: &[&str] = &["command_output", "command_stop"];

/// The report and README turns: reads, the shell, and the one write.
pub const FINALIZE_TOOLS: &[&str] = &[
    "fs_read_text",
    "fs_list_dir",
    "code_grep",
    "code_glob",
    "run_command",
    "fs_write_text",
    RECALL_TOOL,
];

const WEB_RESEARCH_TOOLS: &[&str] = &["web_search", "research_url"];

/// What a confined run's turns may keep of a stage's tools.
const CONFINED_TOOLS: &[&str] = &[
    "fs_read_text",
    "fs_list_dir",
    "code_grep",
    "code_glob",
    RECALL_TOOL,
    "fs_write_text",
    "fs_edit_text",
    "run_command",
    "fs_read_pdf",
    "ask_user_question",
    "haruspex_docs",
    SUBMIT_PREFLIGHT,
    SUBMIT_TASK_LIST,
    SUBMIT_ITERATION_RESULT,
    SUBMIT_PHASE_RESULT,
];

fn owned(tools: &[&str]) -> Vec<String> {
    tools.iter().map(|t| (*t).to_string()).collect()
}

/// Preflight's tools: the question tool only when someone can answer, the
/// web tools only when the job has them on.
pub fn preflight_tools(interactive: bool, web_research: bool) -> Vec<String> {
    let mut tools: Vec<String> = PREFLIGHT_TOOLS
        .iter()
        .filter(|t| interactive || **t != "ask_user_question")
        .map(|t| (*t).to_string())
        .collect();
    if web_research {
        tools.extend(owned(WEB_RESEARCH_TOOLS));
    }
    tools
}

/// A loop turn's tools: the coding tools, those for its background commands,
/// its result tool, and `delegate` when it has subtasks.
pub fn loop_tools(result_tool: &str, subtasks: bool) -> Vec<String> {
    let mut tools = owned(CODING_TURN_TOOLS);
    tools.extend(owned(BACKGROUND_TOOLS));
    tools.push(result_tool.to_string());
    if subtasks {
        tools.push("delegate".into());
    }
    tools
}

pub fn decompose_tools() -> Vec<String> {
    owned(DECOMPOSE_TOOLS)
}

pub fn finalize_tools() -> Vec<String> {
    owned(FINALIZE_TOOLS)
}

/// A stage's tools as a confined run gets them: `haruspex_docs` added, the
/// web, subtasks and everything else outside the project dropped.
pub fn confined_allowlist(tools: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tool in tools.iter().map(String::as_str).chain(["haruspex_docs"]) {
        if CONFINED_TOOLS.contains(&tool) && !out.iter().any(|t| t == tool) {
            out.push(tool.to_string());
        }
    }
    out
}

/// The schema of result tool `name`; `None` for any other name.
pub fn result_tool(name: &str) -> Option<ToolDefinition> {
    match name {
        SUBMIT_PREFLIGHT => Some(ToolDefinition::function(
            SUBMIT_PREFLIGHT,
            "Report the preflight verdict as structured data. Call this exactly once, at \
             the very end — after reading every plan file, resolving every open decision \
             with the user, and writing the decisions file. Set ready=true only when \
             NOTHING is left ambiguous; otherwise ready=false with concrete blockers.",
            json!({
                "type": "object",
                "properties": {
                    "ready": {
                        "type": "boolean",
                        "description": "True when the plan is fully decided and the unattended coding run can start."
                    },
                    "blockers": {
                        "type": "array",
                        "description": "When ready=false: what prevents the run (e.g. \"plan directory is empty\", \"phase 2 contradicts phase 4 about the storage layer\").",
                        "items": { "type": "string" }
                    },
                    "decisions_resolved": {
                        "type": "number",
                        "description": "How many open decisions were resolved with the user this session."
                    }
                },
                "required": ["ready"]
            }),
        )),
        SUBMIT_TASK_LIST => Some(ToolDefinition::function(
            SUBMIT_TASK_LIST,
            "Report the decomposed coding checklist as structured data. Call this exactly \
             once, at the end. List EVERY step needed to implement the whole plan, in \
             strict dependency order (each step may rely only on earlier steps). Each \
             step must be small and atomic: independently implementable, verifiable, and \
             committable in one sitting.",
            json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "description": "Every atomic coding step, in dependency order. Cover the whole plan — a realistic project decomposes into many small steps, not a few big ones.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {
                                    "type": "string",
                                    "description": "Short imperative title, e.g. \"Add the /health endpoint\"."
                                },
                                "description": {
                                    "type": "string",
                                    "description": "1–3 sentences: the concrete deliverable and how to verify it works."
                                },
                                "phase": {
                                    "type": "string",
                                    "description": "Phase (verification group) this step belongs to, e.g. \"Game engine\". Steps sharing a phase are deep-verified together when the last of them completes. Reuse the plan's own phase titles when it has them; for an unphased plan, invent 3–7 coherent groups in dependency order. Give EVERY step a phase."
                                }
                            },
                            "required": ["title"]
                        }
                    }
                },
                "required": ["items"]
            }),
        )),
        SUBMIT_PHASE_RESULT => Some(ToolDefinition::function(
            SUBMIT_PHASE_RESULT,
            "End a phase-context turn. Call exactly once, at the very end — after the \
             whole phase is implemented and the verification command passes (run it \
             yourself), or when you are genuinely stuck. The note should summarise \
             what was built or say what is stuck.",
            json!({
                "type": "object",
                "properties": {
                    "note": {
                        "type": "string",
                        "description": "One-paragraph phase summary, or what is stuck."
                    }
                },
                "required": ["note"]
            }),
        )),
        SUBMIT_ITERATION_RESULT => Some(ToolDefinition::function(
            SUBMIT_ITERATION_RESULT,
            "Report the outcome of THIS iteration as structured data. Call exactly once, \
             at the very end. Report status \"done\" ONLY when the step is implemented and \
             verified working; otherwise \"failed\" with a note diagnosing what went wrong \
             and what the next attempt should try differently.",
            json!({
                "type": "object",
                "properties": {
                    "item_id": {
                        "type": "string",
                        "description": "The id of the one item you were asked to work on, e.g. \"03\"."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["done", "failed"],
                        "description": "\"done\" = implemented and verified; \"failed\" = anything less."
                    },
                    "note": {
                        "type": "string",
                        "description": "For done: one line on what was built and how it was verified. For failed: what broke, the evidence (test output, error), and what to try next."
                    }
                },
                "required": ["item_id", "status", "note"]
            }),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_muted_preflight_has_no_question_tool() {
        assert!(preflight_tools(true, false).contains(&"ask_user_question".to_string()));
        let muted = preflight_tools(false, true);
        assert!(!muted.contains(&"ask_user_question".to_string()));
        assert!(muted.contains(&"web_search".to_string()));
        assert!(!preflight_tools(true, false).contains(&"research_url".to_string()));
    }

    #[test]
    fn a_confined_stage_keeps_project_and_result_tools_and_gains_the_docs() {
        let tools: Vec<String> = [
            "fs_read_text",
            "web_search",
            "mcp__github__get_issue",
            "submit_preflight",
        ]
        .iter()
        .map(|t| (*t).to_string())
        .collect();
        assert_eq!(
            confined_allowlist(&tools),
            vec!["fs_read_text", "submit_preflight", "haruspex_docs"]
        );
        let loop_turn = confined_allowlist(&loop_tools(SUBMIT_PHASE_RESULT, true));
        for kept in [
            "fs_write_text",
            "fs_edit_text",
            "run_command",
            SUBMIT_PHASE_RESULT,
        ] {
            assert!(loop_turn.contains(&kept.to_string()), "{kept}");
        }
        // Its commands run in a sandbox, which starts none in the background.
        for gone in [
            "web_search",
            "research_url",
            "delegate",
            "command_output",
            "command_stop",
        ] {
            assert!(!loop_turn.contains(&gone.to_string()), "{gone}");
        }
    }

    #[test]
    fn each_result_tool_has_a_schema_and_nothing_else_does() {
        for name in [
            SUBMIT_PREFLIGHT,
            SUBMIT_TASK_LIST,
            SUBMIT_PHASE_RESULT,
            SUBMIT_ITERATION_RESULT,
        ] {
            assert_eq!(result_tool(name).unwrap().function.name, name);
        }
        assert!(result_tool("fs_write_text").is_none());
    }
}
