//! Agent Skills (agentskills.io): folders holding a `SKILL.md` whose YAML
//! frontmatter names and describes the skill, and whose body tells the model
//! how to do something.
//!
//! This module finds them, parses them leniently and serves them to every
//! window. Whether a skill reaches a turn — enabled, trusted, autonomous use
//! on — is the frontend's business; it passes in only the folders it wants
//! searched (`extra_dirs`, and `project_root` only for a repo the user
//! trusts).
//!
//! Sources, lowest precedence first (`SkillSource` order):
//!   built-in → extra folders from Settings → `~/.agents/skills/` →
//!   `<app data>/skills/` → the project's `.agents/skills/` and
//!   `.claude/skills/`.
//! Project overrides user, the convention every client follows; Haruspex's
//! own folder overrides folders shared with other tools.

pub(crate) mod agents_md;
pub(crate) mod origin;
pub(crate) use haruspex_services::skills::discover;
use haruspex_services::skills::parse;
use haruspex_services::skills::shipped;
pub(crate) mod write;

pub use haruspex_services::skills::catalog::{
    builds_on_of, delete_user_skill, SkillDoc, SkillNeed, SkillSource, SkillSummary, BUILTINS,
};

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use discover::Root;
use write::{Destinations, SkillDraft, SkillWriteRequest};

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

/// One file from inside the skill `name`'s folder.
#[tauri::command]
pub async fn skill_read_file(
    app: AppHandle,
    name: String,
    path: String,
    extra_dirs: Vec<String>,
    project_root: Option<String>,
) -> Result<String, String> {
    let roots = roots(&app, &extra_dirs, project_root.as_deref());
    blocking(move || {
        let all = discover::discover(&roots, BUILTINS);
        let skill =
            discover::find(&all, &name).ok_or_else(|| format!("no skill named \"{name}\""))?;
        let dir = skill
            .dir
            .as_deref()
            .ok_or_else(|| format!("\"{name}\" is built in and has no other files"))?;
        discover::read_file(dir, &path)
    })
    .await
}

/// Check a `create_skill` or `update_skill` request and build the `SKILL.md`
/// to show the user. An error is the reason to give the model.
#[tauri::command]
pub async fn skill_draft(
    app: AppHandle,
    request: SkillWriteRequest,
    extra_dirs: Vec<String>,
    project_root: Option<String>,
) -> Result<SkillDraft, String> {
    let roots = roots(&app, &extra_dirs, project_root.as_deref());
    let user = user_skills_dir(&app).ok_or("the app data folder is unavailable")?;
    blocking(move || {
        let all = discover::discover(&roots, BUILTINS);
        let dest = Destinations {
            user: &user,
            project_root: project_root.as_deref().map(Path::new),
        };
        write::draft(&all, &dest, &request)
    })
    .await
}

/// Write the `SKILL.md` text the user approved for `request`, returning the
/// file's path. The folder is worked out again here rather than taken from
/// the draft.
#[tauri::command]
pub async fn skill_save(
    app: AppHandle,
    request: SkillWriteRequest,
    text: String,
    extra_dirs: Vec<String>,
    project_root: Option<String>,
) -> Result<String, String> {
    let roots = roots(&app, &extra_dirs, project_root.as_deref());
    let user = user_skills_dir(&app).ok_or("the app data folder is unavailable")?;
    blocking(move || {
        let all = discover::discover(&roots, BUILTINS);
        let dest = Destinations {
            user: &user,
            project_root: project_root.as_deref().map(Path::new),
        };
        write::save(&all, &dest, &request, &text).map(|p| p.to_string_lossy().into_owned())
    })
    .await
}

/// Where `/init` would write the repo's `AGENTS.md` for a shell in `cwd`, and
/// what is there now.
#[tauri::command]
pub async fn agents_md_draft(cwd: String) -> Result<agents_md::AgentsMdDraft, String> {
    blocking(move || agents_md::draft(Path::new(&cwd))).await
}

/// Write the `AGENTS.md` text the user approved, returning the file's path.
#[tauri::command]
pub async fn agents_md_save(cwd: String, text: String) -> Result<String, String> {
    blocking(move || {
        agents_md::save(Path::new(&cwd), &text).map(|p| p.to_string_lossy().into_owned())
    })
    .await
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

/// The project `cwd` is in: the nearest ancestor (or `cwd` itself) holding a
/// `.git` entry. Outside any repo, the nearest folder with its own `AGENTS.md`
/// or `CLAUDE.md`, below the home folder: a project of plain files has
/// instructions too, but a shell sitting in `~` doesn't treat the home
/// directory's skills as a project's.
pub fn find_project_root(cwd: &Path) -> Option<PathBuf> {
    project_root_in(cwd, crate::env_util::home_dir().as_deref())
}

/// Where `/init` writes for a shell in `cwd`: its project, or outside one the
/// folder itself, unless that is the home folder or above it.
pub fn instructions_root(cwd: &Path) -> Option<PathBuf> {
    let home = crate::env_util::home_dir();
    project_root_in(cwd, home.as_deref())
        .or_else(|| below_home(cwd, cwd, home.as_deref()).then(|| cwd.to_path_buf()))
}

fn project_root_in(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(repo) = cwd.ancestors().find(|dir| dir.join(".git").exists()) {
        return Some(repo.to_path_buf());
    }
    cwd.ancestors()
        .take_while(|dir| below_home(dir, cwd, home))
        .find(|dir| {
            ["AGENTS.md", "CLAUDE.md"]
                .iter()
                .any(|f| dir.join(f).is_file())
        })
        .map(Path::to_path_buf)
}

/// Whether `dir` is inside the home folder, or anywhere but the home folder
/// and its parents. With no home folder known, only `cwd` itself counts.
fn below_home(dir: &Path, cwd: &Path, home: Option<&Path>) -> bool {
    match home {
        Some(home) => !home.starts_with(dir),
        None => dir == cwd,
    }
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
    fn finds_the_repo_root_from_a_subfolder() {
        let base = temp_dir("root");
        fs::create_dir_all(base.join("repo/.git")).unwrap();
        fs::create_dir_all(base.join("repo/src/deep")).unwrap();
        assert_eq!(
            find_project_root(&base.join("repo/src/deep")),
            Some(base.join("repo"))
        );
        // A worktree's .git is a file, not a folder.
        fs::create_dir_all(base.join("wt/src")).unwrap();
        fs::write(base.join("wt/.git"), "gitdir: elsewhere").unwrap();
        assert_eq!(
            find_project_root(&base.join("wt/src")),
            Some(base.join("wt"))
        );
        fs::create_dir_all(base.join("plain")).unwrap();
        assert_eq!(find_project_root(&base.join("plain")), None);
    }

    #[test]
    fn a_folder_of_plain_files_is_a_project_once_it_has_instructions() {
        let home = temp_dir("plain_home");
        let project = home.join("songs/examples");
        fs::create_dir_all(&project).unwrap();
        assert_eq!(project_root_in(&project, Some(home.as_path())), None);
        fs::write(home.join("songs/AGENTS.md"), "rules").unwrap();
        assert_eq!(
            project_root_in(&project, Some(home.as_path())),
            Some(home.join("songs"))
        );
        // The home folder's own file doesn't make every folder in it a project.
        fs::write(home.join("CLAUDE.md"), "mine").unwrap();
        fs::create_dir_all(home.join("other")).unwrap();
        assert_eq!(
            project_root_in(&home.join("other"), Some(home.as_path())),
            None
        );
        assert_eq!(project_root_in(&home, Some(home.as_path())), None);
    }

    #[test]
    fn without_a_home_folder_only_the_folder_itself_counts() {
        let base = temp_dir("plain_nohome");
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/AGENTS.md"), "rules").unwrap();
        assert_eq!(project_root_in(&base.join("a/b"), None), None);
        assert_eq!(project_root_in(&base.join("a"), None), Some(base.join("a")));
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
