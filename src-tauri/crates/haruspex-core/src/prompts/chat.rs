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

    sections.join("\n\n")
}
