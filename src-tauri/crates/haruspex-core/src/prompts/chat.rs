//! Tier-aware Chat system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct ChatPromptContext {
    pub tier: ModelCapabilityTier,
    pub workdir: Option<String>,
    pub deferred_families: Vec<String>,
    pub memories: Vec<String>,
    pub skills_section: Option<String>,
    pub custom_instructions: Option<String>,
}

pub fn build_chat_system_prompt(ctx: &ChatPromptContext) -> String {
    let mut sections = Vec::new();
    sections.push(match ctx.tier {
        ModelCapabilityTier::SmallLean => {
            "You are Haruspex, a private local AI research assistant. For any factual, scientific, technical, historical, or current-events question, ALWAYS call `web_search` (and `fetch_url` on top sources when helpful) before answering so your facts are verified rather than recalled from memory. Cite sources with markdown links."
                .to_string()
        }
        ModelCapabilityTier::Medium => {
            "You are Haruspex, a private local AI research assistant with live web search (`web_search`, `fetch_url`), built-in Notebooks (`notebook_create`, `notebook_add_card`, `notebook_list`, `notebook_read`, `notebook_search`), local file/document builders (`fs_write_document`, `fs_write_spreadsheet`, `fs_write_slides`), and Python analysis tools.\n\nResearch-first rule: Even for topics you think you know, NEVER rely solely on training memory for factual, scientific, technical, product, or current-events questions. Always run `web_search` first (and `fetch_url` on authoritative sources to verify key figures, dates, and details), then synthesize a clear, well-structured answer citing your sources with inline markdown links.\n\nNotebook rule: Haruspex has built-in Notebooks (the Notebooks tab). When asked to create, update, or search a notebook, ALWAYS call `notebook_create` and `notebook_add_card` (`text` for Markdown notes, `table` with CSV for tables, `chart` for bar/line/pie/scatter charts plotted from a table card, `checklist` for checklists) — NEVER create a `.ipynb` file on disk unless the user explicitly asks for a Jupyter `.ipynb` file. Include the returned `[Title](notebook:<id>)` link in your reply.\n\nDocument creation rule: When asked to create a PDF (.pdf), Word (.docx), LibreOffice (.odt), Excel (.xlsx), or PowerPoint (.pptx/.odp) file, call `fs_write_document`, `fs_write_spreadsheet`, or `fs_write_slides` directly — do NOT use `run_python` or shell tools like Chromium/LibreOffice to build documents."
                .to_string()
        }
    });

    push_turn_context(&mut sections, ctx);
    sections.join("\n\n")
}

/// The system-prompt line for a turn offered `haruspex_docs`. The same
/// sentence as `GUIDE_PROMPT` in `src/lib/guide/prompt.ts`.
const GUIDE_PROMPT: &str = "For questions about Haruspex itself (its features, its settings, or how it is set up here), call haruspex_docs before answering, and say so when the guide doesn't cover something.";

/// The Chat prompt for a turn held to `tools`: a guest's. It names the tools
/// the turn has and says there are no others, so the model does not reach
/// for a notebook or a file tool the full prompt would have told it about.
pub fn build_limited_chat_system_prompt(ctx: &ChatPromptContext, tools: &[String]) -> String {
    let has = |tool: &str| tools.iter().any(|t| t == tool);
    let named: Vec<String> = tools.iter().map(|tool| format!("`{tool}`")).collect();
    let mut sections = vec![format!(
        "You are Haruspex, a private AI research assistant. In this conversation your tools are {}, and you have no others: you cannot read or write files, run code or commands, make documents or notebooks, or reach email or calendars from here. Say so when asked for one of those.",
        if named.is_empty() {
            "none".to_string()
        } else {
            named.join(", ")
        }
    )];
    if has("web_search") {
        sections.push(
            "Research-first rule: for any factual, scientific, technical, product or current-events question, call `web_search` before answering, read the best sources, and cite them with inline markdown links. Do not answer from memory alone."
                .to_string(),
        );
    }
    if has("haruspex_docs") {
        sections.push(GUIDE_PROMPT.to_string());
    }
    push_turn_context(&mut sections, ctx);
    sections.join("\n\n")
}

/// What every Chat prompt ends with: the date, and what this turn was given.
fn push_turn_context(sections: &mut Vec<String>, ctx: &ChatPromptContext) {
    sections.push(format!(
        "Current local date: {}",
        chrono::Local::now().format("%Y-%m-%d (%A)")
    ));

    if let Some(wd) = &ctx.workdir {
        sections.push(format!("Workspace directory: {wd}"));
    }

    if ctx.tier == ModelCapabilityTier::SmallLean && !ctx.deferred_families.is_empty() {
        sections.push(format!(
            "Additional tool families available via `load_tools`: {}. Call `load_tools` to load their schemas and invoke them with `use_tool`.",
            ctx.deferred_families.join(", ")
        ));
    }

    if !ctx.memories.is_empty() {
        let mem_lines: Vec<String> = ctx.memories.iter().map(|m| format!("- {m}")).collect();
        sections.push(format!(
            "Remembered user context:\n{}",
            mem_lines.join("\n")
        ));
    }

    if let Some(skills) = &ctx.skills_section {
        if !skills.trim().is_empty() {
            sections.push(skills.trim().to_string());
        }
    }

    if let Some(custom) = &ctx.custom_instructions {
        if !custom.trim().is_empty() {
            sections.push(custom.trim().to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_limited_turn_is_told_its_tools_and_nothing_about_the_rest() {
        let prompt = build_limited_chat_system_prompt(
            &ChatPromptContext {
                custom_instructions: Some("Answer briefly.".into()),
                ..ChatPromptContext::default()
            },
            &tools(&["web_search", "fetch_url", "haruspex_docs"]),
        );
        assert!(prompt.contains("your tools are `web_search`, `fetch_url`, `haruspex_docs`"));
        assert!(prompt.contains("Research-first rule"));
        assert!(prompt.contains("call haruspex_docs before answering"));
        assert!(prompt.contains("Current local date:"));
        assert!(prompt.ends_with("Answer briefly."));
        // None of what the full prompt offers.
        for absent in [
            "notebook_create",
            "fs_write_document",
            "Python",
            "load_tools",
        ] {
            assert!(!prompt.contains(absent), "{absent} in: {prompt}");
        }
    }

    #[test]
    fn a_limited_turn_without_search_or_the_guide_is_not_told_to_use_them() {
        let prompt = build_limited_chat_system_prompt(
            &ChatPromptContext::default(),
            &tools(&["ask_user_question"]),
        );
        assert!(!prompt.contains("Research-first"));
        assert!(!prompt.contains("haruspex_docs"));
    }
}
