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

/// The App Toolchest app the project deploys to, as its turns are told.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeployNote {
    /// The MCP server whose tools go with it; not said.
    pub server_id: String,
    pub app: String,
    pub template: String,
    pub preview_url: Option<String>,
    pub live_url: Option<String>,
    /// The project's branch that deploys.
    pub branch: String,
    /// A change to the preview's data may reach a live site: it is published,
    /// and doesn't say that each has data of its own (`split_data`).
    pub shares_live_data: bool,
    /// The session's folder is a linked git worktree.
    pub linked_worktree: bool,
    /// The app was made empty for a project with code of its own, and nothing
    /// was pushed to it yet.
    pub waiting: bool,
    pub push: PushBy,
}

/// What updates the preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PushBy {
    #[default]
    Git,
    /// `deploy_push`: the project's git has no token.
    Tool,
    /// Nothing: that, in a session that only reads.
    Nobody,
}

/// What a session is told of the app its project deploys to.
pub fn deploy_note(n: &DeployNote) -> String {
    let (app, branch) = (&n.app, &n.branch);
    let at = |url: &Option<String>| {
        url.as_deref()
            .map(|u| format!(" ({u})"))
            .unwrap_or_default()
    };
    let git_push = match branch.as_str() {
        "main" => "git push toolchest main".to_string(),
        other => format!("git push toolchest {other}:main"),
    };
    let first = if n.waiting {
        format!(
            "- The app is empty and waits for its first push. When the user wants this project on it, call `template_guide` with template `{}` and compare the project with it. Tell the user which changes it needs, make them, {}.",
            n.template,
            match n.push {
                PushBy::Git => "commit, and push",
                PushBy::Tool => "and call `deploy_push`",
                PushBy::Nobody => "and leave the push to a session that may write",
            }
        )
    } else {
        "- Read the project's AGENTS.md first: it has the rules of the app's stack.".to_string()
    };
    let update = match n.push {
        PushBy::Tool => "- To update the preview, call `deploy_push` with a commit message. It commits the project's changes, pushes them and waits for the preview. You don't need to ask. This project's git has no token, so a push from a command fails. Then look at the result with `preview_console` and `preview_screenshot`.".to_string(),
        PushBy::Nobody => "- This session only reads, so it can't update the preview. Look at what is there with `app_sync_status`, `preview_console` and `preview_screenshot`.".to_string(),
        PushBy::Git => format!("- To update the preview, commit and run `{git_push}`. You don't need to ask. Then call `app_sync_status` until it is synced, and look at the result with `preview_console` and `preview_screenshot`."),
    };
    let mut out = format!(
        "DEPLOYMENT:\nThis project deploys to the App Toolchest app `{app}` (template {}). It has a preview{} and a live site{}.\n\
         {first}\n\
         {update}\n\
         - Pushing never publishes. `app_promote` publishes a commit to the live site and `app_rollback` puts an earlier one back. The user is asked each time, so call them only when the user wants that.\n\
         - Never force-push.",
        n.template,
        at(&n.preview_url),
        at(&n.live_url),
    );
    if n.linked_worktree && n.push != PushBy::Nobody {
        out.push_str(&format!(
            "\n- This folder is a linked git worktree, and only branch `{branch}` deploys. Merge your work into `{branch}`, in the checkout that has it, before you push."
        ));
    }
    if n.shares_live_data {
        out.push_str(
            "\n- The preview and the live site may share one database. A push that changes `pb_migrations/` or `pb_hooks/` then reaches the live data, so the user is asked first; so is `app_restart`.",
        );
        if n.push == PushBy::Git {
            out.push_str(
                " Commit in one command and push in another, so that it's clear what a push contains.",
            );
        }
    }
    out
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

    #[test]
    fn a_deploy_note_says_how_to_push_and_when_the_user_is_asked() {
        let note = DeployNote {
            server_id: "at".into(),
            app: "notes".into(),
            template: "web-pocketbase".into(),
            preview_url: Some("http://notes-preview.localhost".into()),
            live_url: Some("http://notes.localhost".into()),
            branch: "main".into(),
            shares_live_data: false,
            linked_worktree: false,
            waiting: false,
            push: PushBy::Git,
        };
        assert_eq!(
            deploy_note(&note),
            "DEPLOYMENT:\n\
             This project deploys to the App Toolchest app `notes` (template web-pocketbase). It has a preview (http://notes-preview.localhost) and a live site (http://notes.localhost).\n\
             - Read the project's AGENTS.md first: it has the rules of the app's stack.\n\
             - To update the preview, commit and run `git push toolchest main`. You don't need to ask. Then call `app_sync_status` until it is synced, and look at the result with `preview_console` and `preview_screenshot`.\n\
             - Pushing never publishes. `app_promote` publishes a commit to the live site and `app_rollback` puts an earlier one back. The user is asked each time, so call them only when the user wants that.\n\
             - Never force-push."
        );
        let new = deploy_note(&DeployNote {
            waiting: true,
            branch: "trunk".into(),
            ..note.clone()
        });
        assert!(new.contains("`template_guide` with template `web-pocketbase`"));
        assert!(new.contains("`git push toolchest trunk:main`"));
        assert!(!new.contains("AGENTS.md"));
        for (waiting, push) in [
            (true, PushBy::Tool),
            (false, PushBy::Tool),
            (true, PushBy::Nobody),
            (false, PushBy::Nobody),
        ] {
            let user = deploy_note(&DeployNote {
                waiting,
                branch: "trunk".into(),
                linked_worktree: true,
                shares_live_data: true,
                push,
                ..note.clone()
            });
            assert!(!user.contains("git push"), "{user}");
            assert_eq!(
                user.contains("`deploy_push`"),
                push == PushBy::Tool,
                "{user}"
            );
            assert_eq!(user.contains("can't update"), push == PushBy::Nobody);
            assert!(user.contains("so is `app_restart`"));
            assert!(!user.contains("in another"), "{user}");
        }
        let odd = deploy_note(&DeployNote {
            branch: "trunk".into(),
            linked_worktree: true,
            shares_live_data: true,
            ..note
        });
        assert!(odd.contains("`git push toolchest trunk:main`"));
        assert!(odd.contains("Merge your work into `trunk`"));
        assert!(odd.contains("may share one database"));
    }
}
