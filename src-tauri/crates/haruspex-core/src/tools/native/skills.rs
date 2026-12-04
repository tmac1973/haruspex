//! Native skill tools (`load_skill`, `read_skill_file`, `create_skill`,
//! `update_skill`, `write_agents_md`) and prompt catalog builder.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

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
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let skill_md = dir.join("SKILL.md");
        let Ok(content) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        out.push(SkillCatalogEntry {
            name: name.to_string(),
            description: parse_skill_description(&content),
            dir,
            project,
        });
    }
}

/// Discover available skills from the user data directory (`<data_dir>/skills`)
/// and optional workspace (`<workdir>/.haruspex/skills`, `<workdir>/.agents/skills`).
pub fn list_skill_catalog(data_dir: &Path, workdir: Option<&Path>) -> Vec<SkillCatalogEntry> {
    let mut entries = Vec::new();
    if let Some(wd) = workdir {
        scan_skills_dir(&wd.join(".haruspex").join("skills"), true, &mut entries);
        scan_skills_dir(&wd.join(".agents").join("skills"), true, &mut entries);
    }
    scan_skills_dir(&data_dir.join("skills"), false, &mut entries);
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries.dedup_by(|a, b| a.name == b.name);
    entries
}

/// Render a compact skills prompt section listing available skills for `load_skill`.
pub fn render_skills_prompt_section(entries: &[SkillCatalogEntry]) -> Option<String> {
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

fn find_skill_dir(data_dir: &Path, workdir: Option<&Path>, name: &str) -> Option<PathBuf> {
    let valid = validate_skill_name(name).ok()?;
    for entry in list_skill_catalog(data_dir, workdir) {
        if entry.name == valid {
            return Some(entry.dir);
        }
    }
    None
}

pub struct LoadSkillTool {
    data_dir: PathBuf,
}

impl LoadSkillTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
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
        let Some(dir) = find_skill_dir(&self.data_dir, ctx.workdir.as_deref(), name) else {
            return ToolOutput::err(format!("Error: skill '{name}' not found"));
        };
        match std::fs::read_to_string(dir.join("SKILL.md")) {
            Ok(body) => ToolOutput::ok(body),
            Err(e) => ToolOutput::err(format!("Error reading skill '{name}': {e}")),
        }
    }
}

pub struct ReadSkillFileTool {
    data_dir: PathBuf,
}

impl ReadSkillFileTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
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
            deferred_on_lean: true,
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
        let Some(dir) = find_skill_dir(&self.data_dir, ctx.workdir.as_deref(), skill) else {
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
    data_dir: &Path,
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
        data_dir.join("skills")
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

pub struct CreateSkillTool {
    data_dir: PathBuf,
}
impl CreateSkillTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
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
        write_skill_approved(
            &self.data_dir,
            ctx,
            name,
            &content,
            is_project_scope(&args),
            false,
        )
        .await
    }
}

pub struct UpdateSkillTool {
    data_dir: PathBuf,
}
impl UpdateSkillTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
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
        write_skill_approved(
            &self.data_dir,
            ctx,
            name,
            &content,
            is_project_scope(&args),
            true,
        )
        .await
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
