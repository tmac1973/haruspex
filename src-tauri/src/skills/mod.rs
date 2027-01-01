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

use haruspex_core::skills::discover;
use haruspex_services::skills::project::{
    find_project_root, project_instructions, ProjectInstructions,
};
use haruspex_services::skills::{agents_md, shipped};

pub use haruspex_services::skills::catalog::{delete_user_skill, SkillDoc, SkillSummary};

use std::path::{Path, PathBuf};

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
