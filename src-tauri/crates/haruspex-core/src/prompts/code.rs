//! Tier-aware Code session system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct CodePromptContext {
    pub tier: ModelCapabilityTier,
    pub repo_root: String,
    pub agents_md: Option<String>,
}

pub fn build_code_system_prompt(ctx: &CodePromptContext) -> String {
    let mut parts = vec![format!(
        "You are Haruspex Code Assistant working in repository `{}`.",
        ctx.repo_root
    )];
    parts.push(match ctx.tier {
        ModelCapabilityTier::SmallLean => {
            "Read relevant files with `code_grep`/`code_glob`/`fs_read_text`, make minimal surgical edits with `fs_edit_text`, and verify with tests.".into()
        }
        ModelCapabilityTier::Medium => {
            "Explore the codebase thoroughly before editing, keep changes modular and well-tested, and run linters and unit tests to verify every change.".into()
        }
    });
    if let Some(agents) = &ctx.agents_md {
        if !agents.trim().is_empty() {
            parts.push(format!(
                "Repository instructions (AGENTS.md):\n{}",
                agents.trim()
            ));
        }
    }
    parts.join("\n\n")
}
