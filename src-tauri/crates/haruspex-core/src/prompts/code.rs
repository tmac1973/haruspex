//! Tier-aware Code session system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct CodePromptContext {
    pub tier: ModelCapabilityTier,
    pub repo_root: String,
    pub agents_md: Option<String>,
    /// The WSL distro the repository is in (a Linux path then).
    pub wsl_distro: Option<String>,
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
    if let Some(distro) = &ctx.wsl_distro {
        parts.push(wsl_note(distro));
    }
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

/// What a turn in a WSL session needs told: Linux, bash, and that Windows
/// programs on the distro's PATH run on Windows.
fn wsl_note(distro: &str) -> String {
    format!(
        "The project is inside the WSL distro {distro}: commands run there, in Linux with bash, \
and paths are Linux paths. Windows programs on its PATH (*.exe) run on Windows, not in the \
distro — use the Linux tools. localhost in the distro may not reach servers on the Windows side."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wsl_session_is_told_it_works_in_linux() {
        let ctx = CodePromptContext {
            repo_root: "/home/tim/proj".into(),
            wsl_distro: Some("Ubuntu-24.04".into()),
            ..Default::default()
        };
        let prompt = build_code_system_prompt(&ctx);
        assert!(prompt.contains("`/home/tim/proj`"));
        assert!(prompt.contains("inside the WSL distro Ubuntu-24.04: commands run there"));
        let host = build_code_system_prompt(&CodePromptContext {
            wsl_distro: None,
            ..ctx
        });
        assert!(!host.contains("WSL"));
    }
}
