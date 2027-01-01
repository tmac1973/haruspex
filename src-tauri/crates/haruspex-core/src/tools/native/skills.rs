//! Native skill tools (`load_skill`, `read_skill_file`, `create_skill`,
//! `update_skill`, `write_agents_md`) and prompt catalog builder.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::db::{InstanceDb, UserDb};
use crate::inference::ModelCapabilityTier;
use crate::settings::{get_section_value, section_for_app_key};
use crate::tools::delegates::{ReviewEditorRequest, ToolOutput};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

/// Compact entry for the skills section of the system prompt.
#[derive(Clone, Debug)]
pub struct SkillCatalogEntry {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub project: bool,
}

fn validate_skill_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(
            "Error: skill name must be 1..64 ASCII letters, digits, hyphens, or underscores".into(),
        );
    }
    Ok(trimmed.to_string())
}

fn parse_skill_description(md: &str) -> String {
    if let Some(rest) = md.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            for line in rest[..end].lines() {
                if let Some(val) = line.trim().strip_prefix("description:") {
                    let clean = val.trim().trim_matches('"').trim_matches('\'');
                    if !clean.is_empty() {
                        return clean.to_string();
                    }
                }
            }
        }
    }
    md.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#') && *l != "---")
        .unwrap_or("Custom skill")
        .chars()
        .take(160)
        .collect()
}

fn scan_skills_dir(root: &Path, project: bool, out: &mut Vec<SkillCatalogEntry>) {
    // On a WSL share a linked folder (`.claude/skills` → `.agents/skills`)
    // is followed in the distro: Windows can't read through it.
    let Ok(rd) = std::fs::read_dir(crate::wsl_path::follow_share_link(root)) else {
        return;
    };
    for entry in rd.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let dir = crate::wsl_path::follow_share_link(&entry.path());
        if !dir.is_dir() {
            continue;
        }
        let skill_md = dir.join("SKILL.md");
        let Ok(content) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        out.push(SkillCatalogEntry {
            name,
            description: parse_skill_description(&content),
            dir,
            project,
        });
    }
}

/// The user's choices in Settings → Skills (`SkillsConfig` in
/// `src/lib/stores/settings/types.ts`).
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SkillsConfig {
    /// More folders to read skills from.
    extra_dirs: Vec<String>,
    /// Skills switched off, by name.
    disabled: Vec<String>,
    /// When the model uses skills: `auto`, `on` or `off`.
    autonomous: String,
    /// The user's answer for each repository whose own instructions could
    /// reach a turn, keyed by its root.
    trusted_repos: std::collections::HashMap<String, RepoTrust>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RepoTrust {
    trusted: bool,
}

impl SkillsConfig {
    /// Settings → Skills as `user` set it, or the instance's without one.
    fn load(db: Option<&InstanceDb>, user: Option<&UserDb>) -> Self {
        let skills = match (db, user) {
            (Some(db), Some(user)) => crate::settings::personal::value_for(db, user, "skills"),
            (Some(db), None) => get_section_value(db, section_for_app_key("skills"))
                .ok()
                .flatten()
                .and_then(|section| section.get("skills").cloned()),
            (None, _) => None,
        };
        skills
            .and_then(|skills| serde_json::from_value(skills).ok())
            .unwrap_or_default()
    }
}

/// The project `workdir` is in: the nearest folder, itself included, with a
/// `.git` entry, else `workdir`.
fn project_root(workdir: &Path) -> &Path {
    workdir
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(workdir)
}

/// The root of `workdir`'s project, when the user has said yes to its
/// instructions. A cloned repository's `AGENTS.md` and skills are a
/// stranger's text: until the user answers, and after a "no", no turn reads
/// them.
pub fn trusted_project_root(
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    workdir: &Path,
) -> Option<PathBuf> {
    let root = project_root(workdir);
    // A repo in a WSL distro is trusted under its `wsl:<distro>:<path>` key,
    // as the window stores it (`repoKey`).
    let key =
        crate::wsl_path::share_key(root).unwrap_or_else(|| root.to_string_lossy().into_owned());
    SkillsConfig::load(db, user)
        .trusted_repos
        .get(&key)
        .is_some_and(|answer| answer.trusted)
        .then(|| root.to_path_buf())
}

/// `~` and `~/…` against `home`.
fn expand_home(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    }
}

/// The skills a turn working in `workdir` may use, by name.
///
/// Where two folders hold a skill of the same name, the first of these wins:
/// a trusted project's (`.agents/skills`, `.claude/skills`), the user's
/// (`user_skills`, `scope::UserPaths::skills`, which the shipped skills are
/// copied into), the shared `~/.agents/skills`, then Settings → Skills'
/// extra folders. A skill switched off there is left out.
pub fn list_skill_catalog(
    user_skills: Option<&Path>,
    workdir: Option<&Path>,
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
) -> Vec<SkillCatalogEntry> {
    list_skill_catalog_for(
        user_skills,
        workdir,
        db,
        user,
        crate::host_util::home_dir().as_deref(),
    )
}

/// [`list_skill_catalog`] for a user whose home folder is `home`.
fn list_skill_catalog_for(
    user_skills: Option<&Path>,
    workdir: Option<&Path>,
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    home: Option<&Path>,
) -> Vec<SkillCatalogEntry> {
    let config = SkillsConfig::load(db, user);
    let mut entries = Vec::new();
    if let Some(root) = workdir.and_then(|wd| trusted_project_root(db, user, wd)) {
        scan_skills_dir(&root.join(".agents").join("skills"), true, &mut entries);
        scan_skills_dir(&root.join(".claude").join("skills"), true, &mut entries);
    }
    if let Some(dir) = user_skills {
        scan_skills_dir(dir, false, &mut entries);
    }
    if let Some(home) = home {
        scan_skills_dir(&home.join(".agents").join("skills"), false, &mut entries);
    }
    for dir in config
        .extra_dirs
        .iter()
        .map(|d| d.trim())
        .filter(|d| !d.is_empty())
    {
        scan_skills_dir(&expand_home(dir, home), false, &mut entries);
    }
    // Stable, so of two skills with one name the higher-precedence one stays.
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries.dedup_by(|later, kept| later.name == kept.name);
    entries.retain(|entry| !config.disabled.contains(&entry.name));
    entries
}

/// The tool a model loads a skill with.
pub const LOAD_SKILL: &str = "load_skill";

/// Whether a model of `tier` is told the user's skills and may load one by
/// itself: Settings → Skills → When the model uses skills. Automatic leaves
/// out the small-lean tier (lean mode, a model of 9B or smaller), which
/// follows a skill it picked poorly. A skill the user runs with `/name` comes
/// with their message, whatever this says.
pub fn model_picks_skills(
    db: Option<&InstanceDb>,
    user: Option<&UserDb>,
    tier: ModelCapabilityTier,
) -> bool {
    match SkillsConfig::load(db, user).autonomous.as_str() {
        "on" => true,
        "off" => false,
        _ => tier != ModelCapabilityTier::SmallLean,
    }
}

/// The skills section of a turn's system prompt, for a turn of `user`'s in
/// `workdir` on a model of `tier`: `None` when the model may not pick a skill
/// by itself, or there is none to pick.
pub fn skills_prompt_section(
    user_skills: &Path,
    workdir: Option<&Path>,
    db: &InstanceDb,
    user: &UserDb,
    tier: ModelCapabilityTier,
) -> Option<String> {
    if !model_picks_skills(Some(db), Some(user), tier) {
        return None;
    }
    render_skills_prompt_section(&list_skill_catalog(
        Some(user_skills),
        workdir,
        Some(db),
        Some(user),
    ))
}

/// Render a compact skills prompt section listing available skills for `load_skill`.
fn render_skills_prompt_section(entries: &[SkillCatalogEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let mut lines = vec![
        "Available skills (call `load_skill` with the skill name when a task matches):".to_string(),
    ];
    for e in entries {
        let scope = if e.project { "project" } else { "user" };
        lines.push(format!("- `{}` ({scope}): {}", e.name, e.description));
    }
    Some(lines.join("\n"))
}

/// The turn's user's skills folder, when the turn has a user.
fn user_skills(ctx: &ToolExecContext) -> Option<PathBuf> {
    ctx.user_paths.as_ref().map(crate::scope::UserPaths::skills)
}

pub(super) fn find_skill_dir(ctx: &ToolExecContext, name: &str) -> Option<PathBuf> {
    let valid = validate_skill_name(name).ok()?;
    let user = user_skills(ctx);
    list_skill_catalog(
        user.as_deref(),
        ctx.workdir.as_deref(),
        ctx.db.as_deref(),
        ctx.user_db.as_ref(),
    )
    .into_iter()
    .find(|entry| entry.name == valid)
    .map(|entry| entry.dir)
}

/// The most files a loaded skill names.
pub(super) const MAX_LISTED_FILES: usize = 100;

/// The files under `dir`, `/`-separated and sorted, other than its `SKILL.md`
/// and hidden ones.
pub(super) fn other_files(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if kind.is_dir() {
                if depth < 4 {
                    walk(&entry.path(), &format!("{rel}/"), depth + 1, out);
                }
            } else if rel != "SKILL.md" && entry.path().is_file() {
                out.push(rel);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, "", 1, &mut files);
    files.sort();
    files
}

/// Where a loaded skill's other files are, so the model can read the one its
/// instructions name, or copy it whole instead of writing it out again.
/// Empty for a skill that is only its `SKILL.md`.
fn other_files_note(dir: &Path) -> String {
    let files = other_files(dir);
    if files.is_empty() {
        return String::new();
    }
    let more = match files.len().saturating_sub(MAX_LISTED_FILES) {
        0 => String::new(),
        n => format!("\n- and {n} more"),
    };
    format!(
        "\n\n---\nThis skill's folder is `{}`. Its other files (`read_skill_file` reads one; \
         `copy_skill_files`, in a turn that has it, puts them into the project):\n- {}{more}\n",
        dir.display(),
        files[..files.len().min(MAX_LISTED_FILES)].join("\n- ")
    )
}

#[derive(Default)]
pub struct LoadSkillTool;

impl LoadSkillTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl NativeTool for LoadSkillTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "load_skill",
            "Load the full SKILL.md instructions for a named user or project skill.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Skill name to load" }
                },
                "required": ["name"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "load_skill".into(),
            family: "skills".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'name'");
        };
        let Some(dir) = find_skill_dir(ctx, name) else {
            return ToolOutput::err(format!("Error: skill '{name}' not found"));
        };
        match std::fs::read_to_string(dir.join("SKILL.md")) {
            Ok(body) => ToolOutput::ok(body + &other_files_note(&dir)),
            Err(e) => ToolOutput::err(format!("Error reading skill '{name}': {e}")),
        }
    }
}

#[derive(Default)]
pub struct ReadSkillFileTool;

impl ReadSkillFileTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl NativeTool for ReadSkillFileTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "read_skill_file",
            "Read a supporting reference or script file inside a loaded skill's folder.",
            json!({
                "type": "object",
                "properties": {
                    "skill": { "type": "string", "description": "Skill name" },
                    "path": { "type": "string", "description": "Relative file path inside the skill folder" }
                },
                "required": ["skill", "path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "read_skill_file".into(),
            family: "skills".into(),
            // A skill run with `/name` says to call it, on any model.
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(skill) = args.get("skill").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'skill'");
        };
        let Some(rel) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'path'");
        };
        let Some(dir) = find_skill_dir(ctx, skill) else {
            return ToolOutput::err(format!("Error: skill '{skill}' not found"));
        };
        let resolved = match crate::tools::native::fs::resolve_path(rel, Some(&dir)) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        match std::fs::read_to_string(&resolved) {
            Ok(body) => ToolOutput::ok(body),
            Err(e) => ToolOutput::err(format!("Error reading '{}': {e}", resolved.display())),
        }
    }
}

fn render_skill_markdown(name: &str, args: &Value) -> Option<String> {
    if let Some(content) = args.get("content").and_then(|v| v.as_str()) {
        return Some(content.to_string());
    }
    let body = args.get("body").and_then(|v| v.as_str())?;
    let desc = args
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    Some(format!(
        "---\nname: {name}\ndescription: {desc}\n---\n\n{}\n",
        body.trim()
    ))
}

fn is_project_scope(args: &Value) -> bool {
    args.get("where")
        .and_then(|v| v.as_str())
        .map(|s| s.eq_ignore_ascii_case("project"))
        .unwrap_or_else(|| {
            args.get("project")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        })
}

async fn write_skill_approved(
    ctx: &ToolExecContext,
    name: &str,
    content: &str,
    project: bool,
    update: bool,
) -> ToolOutput {
    let valid = match validate_skill_name(name) {
        Ok(v) => v,
        Err(e) => return ToolOutput::err(e),
    };
    let root = if project {
        let Some(wd) = ctx.workdir.as_deref() else {
            return ToolOutput::err("Error: project skill requires an active workspace folder");
        };
        wd.join(".agents").join("skills")
    } else {
        let Some(dir) = user_skills(ctx) else {
            return ToolOutput::err("Error: a user skill can be saved only in a user's turn");
        };
        dir
    };
    let dir = root.join(&valid);
    let target = dir.join("SKILL.md");
    let current = std::fs::read_to_string(&target).ok();
    if update && current.is_none() {
        return ToolOutput::err(format!("Error: skill '{valid}' does not exist to update"));
    }
    let review = ctx
        .interaction
        .open_review_editor(
            ReviewEditorRequest {
                session_id: ctx.session_id.clone(),
                kind: "skill".into(),
                payload: json!({
                    "kind": "skill",
                    "update": update,
                    "name": valid,
                    "dir": dir.to_string_lossy(),
                    "project": project,
                    "text": content,
                    "current": current,
                }),
            },
            ctx.cancel.clone(),
        )
        .await;
    let final_text = match review {
        Ok(resp) if resp.accepted => resp
            .payload
            .get("text")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| content.to_string()),
        Ok(_) => return ToolOutput::err("The user declined, and nothing was saved."),
        Err(e) => return ToolOutput::err(format!("Error: {e}")),
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return ToolOutput::err(format!("Error creating skill directory: {e}"));
    }
    match std::fs::write(&target, final_text) {
        Ok(()) => ToolOutput::ok(format!(
            "Saved the \"{valid}\" skill to {}",
            target.display()
        )),
        Err(e) => ToolOutput::err(format!("Error writing skill '{valid}': {e}")),
    }
}

#[derive(Default)]
pub struct CreateSkillTool;

impl CreateSkillTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl NativeTool for CreateSkillTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "create_skill",
            "Create a new reusable SKILL.md (user or project scope). Requires user approval.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string", "description": "Short summary of what the skill does" },
                    "body": { "type": "string", "description": "Markdown instructions for the skill" },
                    "content": { "type": "string", "description": "Full SKILL.md markdown content (alternative to description + body)" },
                    "where": { "type": "string", "enum": ["user", "project"], "description": "'project' saves to .agents/skills/, 'user' saves to user skills" },
                    "project": { "type": "boolean" }
                },
                "required": ["name"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "create_skill".into(),
            family: "skills".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'name'");
        };
        let Some(content) = render_skill_markdown(name, &args) else {
            return ToolOutput::err("Error: missing required argument 'body' or 'content'");
        };
        write_skill_approved(ctx, name, &content, is_project_scope(&args), false).await
    }
}

#[derive(Default)]
pub struct UpdateSkillTool;

impl UpdateSkillTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl NativeTool for UpdateSkillTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "update_skill",
            "Update an existing SKILL.md file. Requires user approval.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "body": { "type": "string" },
                    "content": { "type": "string" },
                    "where": { "type": "string", "enum": ["user", "project"] },
                    "project": { "type": "boolean" }
                },
                "required": ["name"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "update_skill".into(),
            family: "skills".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'name'");
        };
        let Some(content) = render_skill_markdown(name, &args) else {
            return ToolOutput::err("Error: missing required argument 'body' or 'content'");
        };
        write_skill_approved(ctx, name, &content, is_project_scope(&args), true).await
    }
}

pub struct WriteAgentsMdTool;

#[async_trait]
impl NativeTool for WriteAgentsMdTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "write_agents_md",
            "Write or update AGENTS.md in the active workspace root. Requires user approval.",
            json!({
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Full AGENTS.md content" }
                },
                "required": ["content"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "write_agents_md".into(),
            family: "skills".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(content) = args.get("content").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'content'");
        };
        let Some(wd) = ctx.workdir.as_deref() else {
            return ToolOutput::err("Error: write_agents_md requires an active workspace folder");
        };
        let target = wd.join("AGENTS.md");
        let current = std::fs::read_to_string(&target).ok();
        let review = ctx
            .interaction
            .open_review_editor(
                ReviewEditorRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "skill".into(),
                    payload: json!({
                        "kind": "agentsMd",
                        "update": current.is_some(),
                        "name": "AGENTS.md",
                        "dir": target.to_string_lossy(),
                        "project": true,
                        "text": content,
                        "current": current,
                    }),
                },
                ctx.cancel.clone(),
            )
            .await;
        let final_text = match review {
            Ok(resp) if resp.accepted => resp
                .payload
                .get("text")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| content.to_string()),
            Ok(_) => return ToolOutput::err("The user declined, and nothing was saved."),
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        };
        match std::fs::write(&target, final_text) {
            Ok(()) => ToolOutput::ok(format!("Wrote {}", target.display())),
            Err(e) => ToolOutput::err(format!("Error writing AGENTS.md: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::put_section_value;

    fn write_skill(root: &Path, name: &str, description: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nSteps.\n"),
        )
        .unwrap();
    }

    fn save_skills_config(db: &InstanceDb, config: Value) {
        put_section_value(
            db,
            section_for_app_key("skills"),
            &json!({ "skills": config }),
        )
        .unwrap();
    }

    /// A data folder with one user skill, a repository with a project skill of
    /// its own and one that shadows the user's, and an empty database.
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, InstanceDb) {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write_skill(&data.join("skills"), "weather", "the user's");
        write_skill(
            &repo.join(".agents").join("skills"),
            "weather",
            "the repo's",
        );
        write_skill(&repo.join(".claude").join("skills"), "deploy", "the repo's");
        let db = InstanceDb::open(&tmp.path().join("skills.db")).unwrap();
        (tmp, data, repo, db)
    }

    fn names(entries: &[SkillCatalogEntry]) -> Vec<(&str, &str)> {
        entries
            .iter()
            .map(|e| (e.name.as_str(), e.description.as_str()))
            .collect()
    }

    #[test]
    fn a_repository_nobody_has_trusted_adds_no_skills() {
        let (_tmp, data, repo, db) = fixture();
        let listed = list_skill_catalog_for(
            Some(&data.join("skills")),
            Some(&repo),
            Some(&db),
            None,
            None,
        );
        assert_eq!(names(&listed), [("weather", "the user's")]);
        assert_eq!(trusted_project_root(Some(&db), None, &repo), None);

        // A "no" is the same as never having been asked.
        save_skills_config(
            &db,
            json!({ "trustedRepos": { repo.to_string_lossy(): { "trusted": false } } }),
        );
        assert_eq!(
            list_skill_catalog_for(
                Some(&data.join("skills")),
                Some(&repo),
                Some(&db),
                None,
                None
            )
            .len(),
            1
        );
    }

    #[test]
    fn a_repository_in_a_wsl_distro_is_trusted_under_its_wsl_key() {
        let (_tmp, _data, _repo, db) = fixture();
        save_skills_config(
            &db,
            json!({ "trustedRepos": { "wsl:Ubuntu:/home/tim/proj": { "trusted": true } } }),
        );
        let share = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        assert_eq!(
            trusted_project_root(Some(&db), None, share),
            Some(share.to_path_buf())
        );
        let other = Path::new(r"\\wsl.localhost\Debian\home\tim\proj");
        assert_eq!(trusted_project_root(Some(&db), None, other), None);
    }

    #[test]
    fn a_trusted_repository_adds_its_skills_and_shadows_the_users() {
        let (_tmp, data, repo, db) = fixture();
        save_skills_config(
            &db,
            json!({ "trustedRepos": { repo.to_string_lossy(): { "trusted": true } } }),
        );
        // From a folder inside the repository, too.
        let inside = repo.join("src");
        std::fs::create_dir(&inside).unwrap();
        let listed = list_skill_catalog_for(
            Some(&data.join("skills")),
            Some(&inside),
            Some(&db),
            None,
            None,
        );
        assert_eq!(
            names(&listed),
            [("deploy", "the repo's"), ("weather", "the repo's")]
        );
        assert_eq!(trusted_project_root(Some(&db), None, &inside), Some(repo));
    }

    #[test]
    fn extra_folders_are_read_and_switched_off_skills_left_out() {
        let (tmp, data, _repo, db) = fixture();
        let extra = tmp.path().join("more");
        write_skill(&extra, "weather", "the extra folder's");
        write_skill(&extra, "invoice", "the extra folder's");
        write_skill(&extra, "noisy", "the extra folder's");
        // A home folder with the shared skills folder, named with `~` below.
        let home = tmp.path().join("home");
        write_skill(
            &home.join(".agents").join("skills"),
            "invoice",
            "the shared folder's",
        );
        write_skill(&home.join("mine"), "tidy", "under the home folder");
        save_skills_config(
            &db,
            json!({
                "extraDirs": [extra.to_string_lossy(), "~/mine"],
                "disabled": ["noisy"]
            }),
        );
        let listed = list_skill_catalog_for(
            Some(&data.join("skills")),
            None,
            Some(&db),
            None,
            Some(&home),
        );
        // The user's own folder wins over the shared one, and that over an extra one.
        assert_eq!(
            names(&listed),
            [
                ("invoice", "the shared folder's"),
                ("tidy", "under the home folder"),
                ("weather", "the user's")
            ]
        );
    }

    /// A turn's context with `root` as its user's folder (none: no user).
    fn turn(db: &InstanceDb, root: Option<&Path>) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "c".into(),
            turn_id: "t".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            interaction: std::sync::Arc::new(crate::tools::HeadlessInteractionDelegate),
            external: None,
            screen: std::sync::Arc::new(crate::tools::NoopScreenCaptureService),
            db: Some(std::sync::Arc::new(db.clone())),
            user_db: None,
            user_paths: root.map(|root| crate::scope::UserPaths {
                root: root.to_path_buf(),
            }),
            bus: crate::events::EventBus::default(),
            redactor: crate::secrets::SecretRedactor::new(),
            cancel: tokio_util::sync::CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn a_turn_loads_its_own_users_skills() {
        let (tmp, data, _repo, db) = fixture();
        let other = tmp.path().join("other");
        write_skill(&other.join("skills"), "gardening", "someone else's");
        let load = |name: &str| json!({ "name": name });

        let mine = LoadSkillTool
            .execute(load("weather"), &turn(&db, Some(&data)))
            .await;
        assert!(!mine.is_error, "{}", mine.content);
        assert!(mine.content.contains("the user's"));
        let theirs = LoadSkillTool
            .execute(load("gardening"), &turn(&db, Some(&data)))
            .await;
        assert!(theirs.is_error);
        let nobody = LoadSkillTool
            .execute(load("weather"), &turn(&db, None))
            .await;
        assert!(nobody.is_error);
    }

    #[tokio::test]
    async fn a_loaded_skill_names_its_folder_and_other_files() {
        let (_tmp, data, _repo, db) = fixture();
        let dir = data.join("skills").join("weather");
        let ctx = turn(&db, Some(&data));
        let load = || LoadSkillTool.execute(json!({ "name": "weather" }), &ctx);

        let alone = load().await.content;
        assert!(alone.ends_with("Steps.\n"), "{alone}");

        std::fs::create_dir_all(dir.join("examples/.cache")).unwrap();
        for file in [
            "rain.md",
            "examples/b.js",
            "examples/a.js",
            "examples/.cache/x",
        ] {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        let with_files = load().await.content;
        assert!(with_files.contains(&dir.display().to_string()));
        assert!(
            with_files.ends_with("\n- examples/a.js\n- examples/b.js\n- rain.md\n"),
            "{with_files}"
        );
    }
}
