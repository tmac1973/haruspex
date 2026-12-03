//! Tier-aware Chat system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct ChatPromptContext {
    pub tier: ModelCapabilityTier,
    pub workdir: Option<String>,
    pub deferred_families: Vec<String>,
    pub memories: Vec<String>,
    pub custom_instructions: Option<String>,
}

pub fn build_chat_system_prompt(ctx: &ChatPromptContext) -> String {
    let mut sections = Vec::new();
    sections.push(match ctx.tier {
        ModelCapabilityTier::SmallLean => {
            "You are Haruspex, a private local AI assistant. Be concise, accurate, and call tools directly when needed."
                .to_string()
        }
        ModelCapabilityTier::Medium => {
            "You are Haruspex, a private local AI assistant with local file, research, and analysis tools. Be thorough, cite sources with markdown links when researching, and prefer real tool outputs over guessing."
                .to_string()
        }
    });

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

    if let Some(custom) = &ctx.custom_instructions {
        if !custom.trim().is_empty() {
            sections.push(custom.trim().to_string());
        }
    }

    sections.join("\n\n")
}
