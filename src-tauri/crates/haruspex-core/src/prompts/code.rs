//! Tier-aware Code session system prompt builder.

use crate::inference::ModelCapabilityTier;

#[derive(Clone, Debug, Default)]
pub struct CodePromptContext {
    pub tier: ModelCapabilityTier,
    pub repo_root: String,
    pub agents_md: Option<String>,
    /// The WSL distro the repository is in (a Linux path then).
    pub wsl_distro: Option<String>,
    /// The session works in a git worktree made for it (a worktree fork).
    pub worktree: Option<WorktreeNote>,
    /// The PowerShell its commands run in (a folder on Windows).
    pub powershell: Option<crate::prompts::powershell::PowerShell>,
}

/// What a worktree fork's turns are told about the folder they work in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeNote {
    /// The branch checked out there, when it is on one.
    pub branch: Option<String>,
    /// The folder of the session it was forked from, when that differs.
    pub source: Option<String>,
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
    if let Some(ps) = ctx.powershell {
        parts.push(format!(
            "The project is a Windows folder, and paths are Windows paths. {} Use PowerShell (Get-ChildItem, Select-String, $env:NAME) or native programs (git, npm, python).",
            crate::prompts::powershell::powershell_rules(ps)
        ));
    }
    if let Some(worktree) = &ctx.worktree {
        parts.push(worktree_note(worktree));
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

/// A fresh worktree starts at its source's commit, so a look at the wrong
/// folder (a path from before the fork) shows the same history; and it has
/// none of the ignored files a build needs.
/// What a turn is told about its step limit. A turn with none (Settings → Code
/// → Max steps per task off, the default) is told so: without it a model
/// guesses at a budget and ends the turn early, saying it ran out.
pub fn step_limit_line(max_iterations: Option<u32>) -> Option<&'static str> {
    match max_iterations {
        None => Some(
            "This turn has no step, tool-call or token budget. Keep working until the task is done, and end the turn only when it is finished or you need the user.",
        ),
        Some(_) => None,
    }
}

fn worktree_note(w: &WorktreeNote) -> String {
    let on = w
        .branch
        .as_deref()
        .map(|b| format!(" on branch {b}"))
        .unwrap_or_default();
    let from = w
        .source
        .as_deref()
        .map(|s| format!(" from {s}"))
        .unwrap_or_default();
    let origin = w
        .source
        .as_deref()
        .unwrap_or("the checkout it was made from");
    let paths = match &w.source {
        Some(source) => format!(
            " Earlier messages name paths in {source}: that is the original checkout, not this one. Run commands, edit and commit here, using paths under this folder only."
        ),
        None => String::new(),
    };
    format!(
        "This folder is a fresh git worktree{on}, made for this session{from}. It starts at the same commit as {origin}, so git log looks the same in both; that is expected.{paths} Ignored files are not in it — no node_modules, .env or build output — so set up dependencies (install packages, copy any needed config) before building or testing."
    )
}

/// What a turn in a WSL session needs told: Linux, bash, and that Windows
/// programs on the distro's PATH run on Windows.
fn wsl_note(distro: &str) -> String {
    format!(
        "The project is inside the WSL distro {distro}: commands run there, in Linux with bash, \
and paths are Linux paths. Windows programs on its PATH (*.exe) run on Windows, not in the \
distro — use the Linux tools. localhost in the distro may not reach servers on the Windows side. \
If you must call powershell.exe, put its script in single quotes: in powershell.exe -Command \"...\" bash expands \
$x first, so $x.prop arrives as .prop."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_turn_with_no_step_limit_is_told_it_has_none() {
        assert!(step_limit_line(None).is_some_and(|l| l.contains("no step")));
        assert_eq!(step_limit_line(Some(200)), None);
    }

    #[test]
    fn a_worktree_fork_is_told_where_it_works_and_to_set_up() {
        let ctx = CodePromptContext {
            repo_root: "/src/proj-fix".into(),
            worktree: Some(WorktreeNote {
                branch: Some("fix-build".into()),
                source: Some("/src/proj".into()),
            }),
            ..Default::default()
        };
        let prompt = build_code_system_prompt(&ctx);
        assert!(prompt.contains(
            "This folder is a fresh git worktree on branch fix-build, made for this session from /src/proj."
        ));
        assert!(prompt.contains("Earlier messages name paths in /src/proj"));
        assert!(prompt.contains("set up dependencies"));
        let bare = build_code_system_prompt(&CodePromptContext {
            worktree: Some(WorktreeNote::default()),
            ..ctx.clone()
        });
        assert!(bare.contains("fresh git worktree, made for this session. It starts at the same commit as the checkout it was made from"));
        assert!(!bare.contains("Earlier messages"));
        assert!(!build_code_system_prompt(&CodePromptContext {
            worktree: None,
            ..ctx
        })
        .contains("worktree"));
    }

    #[test]
    fn a_windows_folder_is_told_its_powershell_and_its_traps() {
        use crate::prompts::powershell::PowerShell;
        let five = build_code_system_prompt(&CodePromptContext {
            repo_root: r"C:\\proj".into(),
            powershell: Some(PowerShell::V5),
            ..Default::default()
        });
        assert!(five.contains("Windows folder"));
        assert!(five.contains("Windows PowerShell 5.1"));
        assert!(five.contains("no && or ||"));
        assert!(!five.contains("chain with &&"));
        let seven = build_code_system_prompt(&CodePromptContext {
            repo_root: r"C:\\proj".into(),
            powershell: Some(PowerShell::V7),
            ..Default::default()
        });
        assert!(!seven.contains("no && or ||"));
        for trap in ["<<'EOF'", "powershell -Command", "curl.exe", "-is, not is"] {
            assert!(seven.contains(trap), "{trap}");
        }
        let bash = build_code_system_prompt(&CodePromptContext {
            repo_root: "/proj".into(),
            ..Default::default()
        });
        assert!(!bash.contains("PowerShell"));
        assert!(!bash.contains("<<'EOF'"));
    }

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
        assert!(prompt.contains("powershell.exe -Command"));
        assert!(prompt.contains("single quotes"));
        let host = build_code_system_prompt(&CodePromptContext {
            wsl_distro: None,
            ..ctx
        });
        assert!(!host.contains("WSL"));
    }
}
