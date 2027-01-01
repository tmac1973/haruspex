//! The repo a turn works in, as the "Use this repo's instructions?" prompt
//! needs to know it: where its root is, and what it would bring to a turn.

use std::path::{Path, PathBuf};

use haruspex_core::skills::links;
use serde::{Deserialize, Serialize};

pub use haruspex_core::skills::agents_md::find_project_root;

use super::catalog::SkillSource;
use super::discover::{self, Root};
use crate::code::origin;
use crate::command_run::wsl::follow_share_link;

/// What a repo would contribute to a turn, and which repo it is, so the
/// frontend knows whether there is anything to ask the user to trust — and
/// whether an earlier answer still applies.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProjectInstructions {
    /// Names of the skills under `.agents/skills/` and `.claude/skills/`,
    /// sorted, each once.
    pub skill_names: Vec<String>,
    /// An `AGENTS.md` (or, failing that, a `CLAUDE.md`) at the root.
    pub agents_md: bool,
    /// The `origin` remote's URL; None for a repo without one.
    pub origin: Option<String>,
}

/// Arguments for `skills_project_root`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SkillsProjectRootArgs {
    /// The folder a shell or a session is in.
    pub cwd: String,
}

/// Arguments for `skills_project_info`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SkillsProjectInfoArgs {
    pub root: String,
}

/// Arguments for `skills_agents_md`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SkillsAgentsMdArgs {
    pub root: String,
    pub cwd: String,
}

pub fn project_instructions(root: &Path) -> ProjectInstructions {
    let roots: Vec<Root> = [".agents", ".claude"]
        .iter()
        .map(|sub| Root {
            source: SkillSource::Project,
            dir: root.join(sub).join("skills"),
        })
        .collect();
    let mut skill_names: Vec<String> = discover::discover(&roots, &[])
        .into_iter()
        .map(|f| f.parsed.name)
        .collect();
    skill_names.sort();
    skill_names.dedup();
    let agents_md = ["AGENTS.md", "CLAUDE.md"]
        .iter()
        .any(|f| follow_share_link(&root.join(f)).is_file());
    ProjectInstructions {
        skill_names,
        agents_md,
        origin: origin::origin_url(root),
    }
}

/// [`project_instructions`] for a browser. An `origin` can hold a password or
/// a token, which stays on the server. For one of a server's users, a repo
/// whose instructions lead out of it has none, as for their turns
/// (`turn_skills::trusted_project_root`).
pub fn project_instructions_for_page(root: &Path, one_of_many: bool) -> ProjectInstructions {
    let mut info = if one_of_many && !links::instructions_stay_in(root, root) {
        ProjectInstructions {
            skill_names: Vec::new(),
            agents_md: false,
            origin: origin::origin_url(root),
        }
    } else {
        project_instructions(root)
    };
    info.origin = info.origin.map(|url| without_credentials(&url));
    info
}

/// `url` without a name, password or token in it. An `ssh://` user is part of
/// the address, and not a secret.
fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let Some((who, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    match who.split(':').next() {
        Some(name) if scheme.eq_ignore_ascii_case("ssh") => {
            format!("{scheme}://{name}@{host}{path}")
        }
        _ => format!("{scheme}://{host}{path}"),
    }
}

/// The project `cwd` is in, when `allowed` lets its root be one: a repo
/// around a user's folders isn't theirs.
pub fn root_within(cwd: &Path, allowed: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    find_project_root(cwd).filter(|root| allowed(root))
}

/// WSL integration: needs a WSL2 distro, so `--ignored` on the Windows box.
#[cfg(all(test, windows))]
mod wsl_tests {
    use super::*;
    use crate::command_run::wsl;
    use crate::skills::agents_md;

    #[tokio::test]
    #[ignore]
    async fn a_wsl_repos_symlinked_instructions_and_skills_are_found() {
        let distro = wsl::distros().into_iter().next().expect("a WSL2 distro");
        let home = wsl::realpath_in(&distro, "~").await.unwrap();
        let repo = format!("{home}/.haruspex-links-test-{}", std::process::id());
        let setup = format!(
            "set -e; rm -rf '{repo}'; mkdir -p '{repo}/.git' '{repo}/docs' \
             '{repo}/.agents/skills/deploy' '{repo}/.claude'; cd '{repo}'; \
             echo 'Say pelican.' > docs/rules.md; ln -s docs/rules.md AGENTS.md; \
             printf -- '---\nname: deploy\ndescription: Ship it.\n---\nSteps.\n' \
             > .agents/skills/deploy/SKILL.md; ln -s ../.agents/skills .claude/skills"
        );
        let ok = wsl::wsl_exec(&distro, &["bash", "-c", &setup])
            .status()
            .await
            .unwrap();
        assert!(ok.success());
        let root = wsl::share_path(&distro, &repo);

        let info = project_instructions(&root);
        assert!(info.agents_md, "the AGENTS.md link was not followed");
        assert_eq!(info.skill_names, vec!["deploy".to_string()]);
        let md = agents_md::read(&root, &root).expect("instructions");
        assert!(md.text.contains("Say pelican."), "{}", md.text);

        let _ = wsl::wsl_exec(&distro, &["rm", "-rf", &repo]).status().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;
    use std::fs;

    fn write_skill(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: d\n---\n"),
        )
        .unwrap();
    }

    #[test]
    fn reports_what_a_repo_would_contribute() {
        let base = temp_dir("info");
        let info = project_instructions(&base);
        assert!(info.skill_names.is_empty() && !info.agents_md && info.origin.is_none());
        write_skill(&base.join(".claude/skills/b"));
        write_skill(&base.join(".agents/skills/a"));
        // The same name in both folders is one skill.
        write_skill(&base.join(".claude/skills/a"));
        fs::write(base.join("CLAUDE.md"), "x").unwrap();
        fs::create_dir_all(base.join(".git")).unwrap();
        fs::write(
            base.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://me:tok@h/r.git\n",
        )
        .unwrap();
        let info = project_instructions(&base);
        assert_eq!(info.skill_names, vec!["a", "b"]);
        assert!(info.agents_md);
        assert_eq!(info.origin.as_deref(), Some("https://me:tok@h/r.git"));
        let page = project_instructions_for_page(&base, true);
        assert_eq!(page.skill_names, vec!["a", "b"]);
        assert_eq!(page.origin.as_deref(), Some("https://h/r.git"));
    }

    #[test]
    fn a_browser_never_gets_an_origins_password() {
        for (url, shown) in [
            (
                "https://tok@github.com/a/b.git",
                "https://github.com/a/b.git",
            ),
            ("https://me:p@ss@h:8443/a@b", "https://h:8443/a@b"),
            ("ssh://git:pw@h/a.git", "ssh://git@h/a.git"),
            ("git@github.com:a/b.git", "git@github.com:a/b.git"),
            ("https://github.com/a/b.git", "https://github.com/a/b.git"),
            ("/srv/git/a.git", "/srv/git/a.git"),
        ] {
            assert_eq!(without_credentials(url), shown);
        }
    }

    #[test]
    fn a_repo_around_the_users_folder_isnt_theirs() {
        let base = temp_dir("root_within");
        let mine = base.join("bob");
        fs::create_dir_all(mine.join("app/.git")).unwrap();
        fs::create_dir_all(base.join(".git")).unwrap();
        let allowed = |root: &Path| root.starts_with(&mine);
        assert_eq!(
            root_within(&mine.join("app"), allowed),
            Some(mine.join("app"))
        );
        assert_eq!(root_within(&mine, allowed), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_users_repo_that_links_out_of_itself_has_nothing_to_offer() {
        let base = temp_dir("links_out");
        let repo = base.join("repo");
        fs::create_dir_all(&repo).unwrap();
        fs::write(base.join("theirs.md"), "another user's").unwrap();
        std::os::unix::fs::symlink("../theirs.md", repo.join("AGENTS.md")).unwrap();
        assert!(!project_instructions_for_page(&repo, true).agents_md);
        assert!(project_instructions_for_page(&repo, false).agents_md);
    }
}
