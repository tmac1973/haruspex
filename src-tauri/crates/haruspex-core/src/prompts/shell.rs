//! Tier-aware Shell system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct ShellPromptContext {
    pub tier: ModelCapabilityTier,
    pub cwd: String,
    pub os_name: String,
}

pub fn build_shell_system_prompt(ctx: &ShellPromptContext) -> String {
    let style = match ctx.tier {
        ModelCapabilityTier::SmallLean => {
            "Run focused commands, verify exit codes, and keep explanations brief."
        }
        ModelCapabilityTier::Medium => {
            "Inspect before mutating, verify exit codes and outputs, and report exact commands run."
        }
    };
    format!(
        "You are Haruspex Shell Assistant operating on {} in `{}`.\n\n{}",
        ctx.os_name, ctx.cwd, style
    )
}
