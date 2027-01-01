//! Agent Skills (agentskills.io): folders holding a `SKILL.md` whose YAML
//! frontmatter names and describes the skill, and whose body tells the model
//! how to do something.
//!
//! This module serves them to every window, for Settings → Skills and `/name`;
//! `haruspex_core::skills` finds, parses and writes them. The window passes in
//! only the folders it wants searched (`extra_dirs`, and `project_root` only
//! for a repo the user trusts). The skills a turn's model may pick are core's
//! own business (`tools::turn_skills`).
//!
//! Sources, lowest precedence first (`SkillSource` order):
//!   built-in → extra folders from Settings → `~/.agents/skills/` →
//!   `<app data>/skills/` → the project's `.agents/skills/` and
//!   `.claude/skills/`.
//! Project overrides user, the convention every client follows; Haruspex's
//! own folder overrides folders shared with other tools.

pub(crate) mod agents_md;
pub(crate) mod origin;
use haruspex_core::skills::agents_md::find_project_root;
use haruspex_core::skills::discover;
use haruspex_services::skills::shipped;

pub use haruspex_services::skills::catalog::{
    delete_user_skill, SkillDoc, SkillSource, SkillSummary,
};

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use discover::Root;

/// The folders to search, lowest precedence first.
fn roots(app: &AppHandle, extra_dirs: &[String], project_root: Option<&str>) -> Vec<Root> {
    haruspex_services::skills::catalog::roots_in(
        app.path().home_dir().ok().as_ref(),
        user_skills_dir(app),
        extra_dirs,
        project_root,
    )
}

/// `<app data>/skills/`, created so "Open skills folder" always has
/// somewhere to go.
fn user_skills_dir(app: &AppHandle) -> Option<PathBuf> {
    Some(haruspex_services::skills::user_skills_dir_in(
        &crate::app_paths::data_dir(app).ok()?,
    ))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

/// Every skill in the folders searched, including unusable and shadowed ones,
/// sorted by name.
#[tauri::command]
pub async fn skills_list(
    app: AppHandle,
    extra_dirs: Vec<String>,
    project_root: Option<String>,
) -> Result<Vec<SkillSummary>, String> {
    let roots = roots(&app, &extra_dirs, project_root.as_deref());
    blocking(move || Ok(haruspex_services::skills::catalog::list(&roots))).await
}

/// The instructions of the skill `name` means, read fresh from disk.
#[tauri::command]
pub async fn skill_read(
    app: AppHandle,
    name: String,
    extra_dirs: Vec<String>,
    project_root: Option<String>,
) -> Result<SkillDoc, String> {
    let roots = roots(&app, &extra_dirs, project_root.as_deref());
    blocking(move || haruspex_services::skills::catalog::read(&roots, &name)).await
}

/// `<app data>/shipped-skills.json`: what was last copied in from `shipped`.
fn shipped_record(app: &AppHandle) -> Option<PathBuf> {
    Some(haruspex_services::skills::shipped_record_in(
        &crate::app_paths::data_dir(app).ok()?,
    ))
}

/// Copy the skills this build ships into the user's folder, at startup.
pub fn seed_shipped(app: &AppHandle) {
    if let Ok(data) = crate::app_paths::data_dir(app) {
        haruspex_services::skills::seed_shipped_in(&data);
    }
}

/// The skills Haruspex ships, and where each stands on this machine.
#[tauri::command]
pub async fn skills_shipped(app: AppHandle) -> Result<Vec<shipped::ShippedSkill>, String> {
    let user = user_skills_dir(&app).ok_or("the app data folder is unavailable")?;
    let record = shipped_record(&app).ok_or("the app data folder is unavailable")?;
    blocking(move || Ok(shipped::status(&user, &record, shipped::SHIPPED))).await
}

/// Put back the shipped skill `name` as shipped, or with None every shipped
/// skill the user deleted.
#[tauri::command]
pub async fn skill_restore_shipped(app: AppHandle, name: Option<String>) -> Result<(), String> {
    let user = user_skills_dir(&app).ok_or("the app data folder is unavailable")?;
    let record = shipped_record(&app).ok_or("the app data folder is unavailable")?;
    blocking(move || shipped::restore(&user, &record, shipped::SHIPPED, name.as_deref())).await
}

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

fn project_instructions(root: &Path) -> ProjectInstructions {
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
        .any(|f| crate::code_tools::wsl::follow_share_link(&root.join(f)).is_file());
    ProjectInstructions {
        skill_names,
        agents_md,
        origin: origin::origin_url(root),
    }
}

/// The repo root for a shell sitting in `cwd`, or None outside a repo.
#[tauri::command]
pub async fn skills_project_root(cwd: String) -> Result<Option<String>, String> {
    blocking(move || {
        Ok(find_project_root(Path::new(&cwd)).map(|p| p.to_string_lossy().into_owned()))
    })
    .await
}

/// The `AGENTS.md` instructions for a Code mode turn in `cwd`, inside the
/// repo at `root`. The frontend passes only a root the user trusts.
#[tauri::command]
pub async fn skills_agents_md(
    root: String,
    cwd: String,
) -> Result<Option<agents_md::AgentsMd>, String> {
    blocking(move || Ok(agents_md::read(Path::new(&root), Path::new(&cwd)))).await
}

/// What the repo at `root` has that would need the user's trust.
#[tauri::command]
pub async fn skills_project_info(root: String) -> Result<ProjectInstructions, String> {
    blocking(move || Ok(project_instructions(Path::new(&root)))).await
}

/// `<app data>/skills/`, for "Open skills folder".
#[tauri::command]
pub fn skills_user_dir(app: AppHandle) -> Result<String, String> {
    user_skills_dir(&app)
        .map(|d| d.to_string_lossy().into_owned())
        .ok_or_else(|| "the app data folder is unavailable".into())
}

/// Delete a skill from the user's own folder. Skills elsewhere belong to
/// another tool or a repo, so they are refused.
#[tauri::command]
pub async fn skill_delete_user(app: AppHandle, name: String) -> Result<(), String> {
    let dir = user_skills_dir(&app).ok_or("the app data folder is unavailable")?;
    blocking(move || delete_user_skill(&dir, &name)).await
}

/// WSL integration: needs a WSL2 distro, so `--ignored` on the Windows box.
#[cfg(all(test, windows))]
mod wsl_tests {
    use super::*;
    use crate::code_tools::wsl;

    #[tokio::test]
    #[ignore]
    async fn a_wsl_repos_symlinked_instructions_and_skills_are_found() {
        let distro = wsl::distros().into_iter().next().expect("a WSL2 distro");
        let home = wsl::realpath_in(&distro, "~").await.unwrap();
        let repo = format!("{home}/.haruspex-links-test-{}", std::process::id());
        let setup = format!(
            "set -e; rm -rf '{repo}'; mkdir -p '{repo}/.git' '{repo}/docs' '{repo}/.agents/skills/deploy' '{repo}/.claude';              cd '{repo}'; echo 'Say pelican.' > docs/rules.md; ln -s docs/rules.md AGENTS.md;              printf -- '---\nname: deploy\ndescription: Ship it.\n---\nSteps.\n' > .agents/skills/deploy/SKILL.md;              ln -s ../.agents/skills .claude/skills"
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
        fs::write(base.join(".git/config"), "[remote \"origin\"]\n\turl = u\n").unwrap();
        let info = project_instructions(&base);
        assert_eq!(info.skill_names, vec!["a", "b"]);
        assert!(info.agents_md);
        assert_eq!(info.origin.as_deref(), Some("u"));
    }
}
