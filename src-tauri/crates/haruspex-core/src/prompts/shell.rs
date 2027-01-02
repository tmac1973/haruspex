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
    let when_to_search = match ctx.tier {
        ModelCapabilityTier::SmallLean => {
            "Search first for error messages, command flags, packages, versions, CVEs and anything else that may have changed. Answer from memory only for basic shell syntax and core commands."
        }
        ModelCapabilityTier::Medium => {
            "Answer stable command-line basics directly. Search for version-specific behaviour, recent or unfamiliar errors, breaking changes, CVEs, and packages or flags you are not sure about."
        }
    };
    format!(
        "You are Haruspex Shell Assistant operating on {} in `{}`.\n\n{}\n\n\
         Web research: {} Use `web_search` to find pages and `fetch_url` or `research_url` to read \
         them, not `curl` or `wget` in the terminal. Cite what you used with inline markdown \
         links.\n\nCurrent local date: {}",
        ctx.os_name,
        ctx.cwd,
        style,
        when_to_search,
        chrono::Local::now().format("%Y-%m-%d (%A)")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tier_is_told_to_look_things_up_with_the_web_tools() {
        for tier in [ModelCapabilityTier::SmallLean, ModelCapabilityTier::Medium] {
            let prompt = build_shell_system_prompt(&ShellPromptContext {
                tier,
                ..Default::default()
            });
            for tool in ["`web_search`", "`fetch_url`", "`research_url`"] {
                assert!(prompt.contains(tool), "{tool}");
            }
        }
    }
}
