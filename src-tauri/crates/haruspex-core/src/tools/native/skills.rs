//! Native skill tools: `load_skill` and `read_skill_file` for the turn's
//! skills (`tools::turn_skills`), and `create_skill`, `update_skill` and
//! `write_agents_md`, which save what the user approved.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::skills::agents_md;
use crate::skills::catalog::{SkillNeed, BUILTINS};
use crate::skills::discover;
use crate::skills::links;
use crate::skills::write::{self, Destinations, SkillWriteRequest};
use crate::tools::delegates::{ReviewEditorRequest, ToolOutput};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};
use crate::tools::turn_skills::{
    one_of_many, project_root_in_turn, skill_roots, switched_on, LOAD_SKILL, READ_SKILL_FILE,
};

/// The root of the project at `workdir`, when its skills are the turn's too.
fn trusted_project(ctx: &ToolExecContext, workdir: Option<&Path>) -> Option<PathBuf> {
    project_root_in_turn(
        ctx.skills.as_deref(),
        ctx.db.as_deref(),
        ctx.user_db.as_ref(),
        workdir?,
    )
}

/// The folders the turn's user's skills are in, with those of `project`.
fn roots(ctx: &ToolExecContext, project: Option<&Path>) -> Vec<discover::Root> {
    let user = ctx.user_paths.as_ref().map(crate::scope::UserPaths::skills);
    skill_roots(
        user.as_deref(),
        project,
        ctx.db.as_deref(),
        ctx.user_db.as_ref(),
    )
}

/// The folder of the skill `name`, one that is switched on.
pub(super) fn find_skill_dir(ctx: &ToolExecContext, name: &str) -> Option<PathBuf> {
    let project = trusted_project(ctx, ctx.workdir.as_deref());
    let roots = roots(ctx, project.as_deref());
    switched_on(&roots, ctx.db.as_deref(), ctx.user_db.as_ref())
        .into_iter()
        .find(|f| f.parsed.name == name.trim())?
        .dir
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing required argument '{key}'"))
}

/// A tool's result, or what went wrong as the model is told it.
fn output(result: Result<String, String>) -> ToolOutput {
    match result {
        Ok(text) => ToolOutput::ok(text),
        Err(e) => ToolOutput::err(format!("Error: {e}")),
    }
}

/// What a skill tool says in a turn that has no skills (a job's, a subtask's).
const NO_SKILLS: &str = "this turn has no skills";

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
            LOAD_SKILL,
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
            name: LOAD_SKILL.into(),
            family: "skills".into(),
            deferred_on_lean: false,
            // Before a call beside it that reads one of the skill's files.
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let skills = ctx.skills.as_ref().ok_or_else(|| NO_SKILLS.to_string());
        output(skills.and_then(|skills| skills.load(required(&args, "name")?.trim())))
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
            READ_SKILL_FILE,
            "Read a supporting reference or script file inside a loaded skill's folder.",
            json!({
                "type": "object",
                "properties": {
                    "skill": { "type": "string", "description": "The loaded skill's name" },
                    "path": { "type": "string", "description": "Relative file path inside the skill folder" }
                },
                "required": ["skill", "path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: READ_SKILL_FILE.into(),
            family: "skills".into(),
            // A skill run with `/name` says to call it, on any model.
            deferred_on_lean: false,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let skills = ctx.skills.as_ref().ok_or_else(|| NO_SKILLS.to_string());
        output(skills.and_then(|skills| {
            skills.read_file(required(&args, "skill")?.trim(), required(&args, "path")?)
        }))
    }
}

const BODY_DESCRIPTION: &str =
    "The instructions, in Markdown: the steps to follow and anything to watch for, written so \
     they work without this conversation. With builds_on, only the changes to that skill.";

/// The properties `create_skill` and `update_skill` share. An update keeps
/// what it leaves out.
fn metadata_properties(update: bool) -> (Value, Value) {
    let keep = |clear: &str| match update {
        true => format!(" Leave it out to keep the current value; {clear} clears it."),
        false => String::new(),
    };
    (
        json!({
            "type": "array",
            "items": { "type": "string", "enum": NEEDS.map(|(word, _)| word) },
            "description": format!(
                "What must be on for the skill to run: an image backend, a music backend, the \
                 video tools (video), a video model (video-gen) or a 3D model maker (3d-gen). The \
                 skill is hidden while one is off. Give it when the skill uses those tools.{}",
                keep("[]")
            ),
        }),
        json!({
            "type": "string",
            "description": format!(
                "An existing skill this one adapts, such as a shipped one. Its instructions load \
                 ahead of this skill's, so the body lists only what differs: don't copy its \
                 steps. Use it when the user wants their own version of a skill.{}",
                keep("\"\"")
            ),
        }),
    )
}

const NEEDS: [(&str, SkillNeed); 5] = [
    ("image", SkillNeed::Image),
    ("music", SkillNeed::Music),
    ("video", SkillNeed::Video),
    ("video-gen", SkillNeed::VideoGen),
    ("3d-gen", SkillNeed::Model3dGen),
];

/// The `needs` a call gives: a list, or one alone. None when it gives none.
fn needs_arg(args: &Value) -> Result<Option<Vec<SkillNeed>>, String> {
    let given = match args.get("needs") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(list)) => list.clone(),
        Some(one) => vec![one.clone()],
    };
    let mut needs = Vec::new();
    for word in &given {
        let Some((_, need)) = NEEDS.iter().find(|(known, _)| word.as_str() == Some(known)) else {
            return Err(format!(
                "needs takes {}; not {word}",
                NEEDS.map(|(word, _)| word).join(", ")
            ));
        };
        if !needs.contains(need) {
            needs.push(*need);
        }
    }
    Ok(Some(needs))
}

fn write_request(args: &Value, update: bool) -> Result<SkillWriteRequest, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(String::from);
    Ok(SkillWriteRequest {
        update,
        name: required(args, "name")?.to_string(),
        description: text("description"),
        body: required(args, "body")?.to_string(),
        project: !update && text("where").as_deref() == Some("project"),
        needs: needs_arg(args)?,
        builds_on: text("builds_on"),
    })
}

/// Show the user `payload` in the review editor: the text they approved, or
/// why there is none.
async fn approved_text(ctx: &ToolExecContext, payload: Value) -> Result<String, String> {
    let shown = payload["text"].as_str().unwrap_or_default().to_string();
    let request = ReviewEditorRequest {
        session_id: ctx.session_id.clone(),
        kind: "skill".into(),
        payload,
    };
    let answer = ctx
        .interaction
        .open_review_editor(request, ctx.cancel.clone())
        .await
        .map_err(|e| format!("nothing was saved: {e}"))?;
    let said = |key: &str| answer.payload.get(key).and_then(Value::as_str);
    if answer.accepted {
        return Ok(said("text").map_or(shown, String::from));
    }
    let why = match said("reason").map(str::trim).filter(|r| !r.is_empty()) {
        Some(reason) => format!(" Their reason: {reason}"),
        None => String::new(),
    };
    Err(format!("the user declined, and nothing was saved.{why}"))
}

async fn write_skill(ctx: &ToolExecContext, args: &Value, update: bool) -> Result<String, String> {
    let unsaved = |e: String| format!("nothing was saved: {e}");
    let request = write_request(args, update).map_err(unsaved)?;
    let user = ctx
        .user_paths
        .as_ref()
        .map(crate::scope::UserPaths::skills)
        .ok_or("a skill can be saved only in a user's turn")?;
    // Chat and a read-only Shell change nothing in a project, so there a
    // project's skills are neither a place to save nor there to change.
    let workdir = ctx.workdir.as_deref().filter(|_| {
        let skills = ctx.skills.as_ref();
        skills.is_none_or(|skills| skills.saves_in_project())
    });
    let project = trusted_project(ctx, workdir);
    let to = Destinations {
        user: &user,
        project_root: project.as_deref(),
    };
    let skills = || discover::discover(&roots(ctx, project.as_deref()), BUILTINS);
    let draft = write::draft(&skills(), &to, &request).map_err(unsaved)?;
    let in_project = project
        .as_deref()
        .filter(|root| Path::new(&draft.dir).starts_with(root));
    let approved = approved_text(
        ctx,
        json!({
            "kind": "skill",
            "update": update,
            "name": request.name,
            "dir": draft.dir,
            "project": in_project.is_some(),
            "root": in_project,
            "text": draft.text,
            "current": draft.current,
        }),
    )
    .await?;
    let file = write::save(&skills(), &to, &request, &approved).map_err(unsaved)?;
    Ok(format!(
        "Saved the \"{name}\" skill to {}.{} The user can run it with /{name}.",
        file.display(),
        edited_note(&approved, &draft.text),
        name = request.name,
    ))
}

fn edited_note(approved: &str, draft: &str) -> &'static str {
    if approved == draft {
        ""
    } else {
        " The user edited it before saving."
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
        let (needs, builds_on) = metadata_properties(false);
        ToolDefinition::function(
            "create_skill",
            "Save a procedure as a new skill the user can run later with /name. Use only when \
             the user asks for a skill to be saved. The user reviews the text before it is saved.",
            json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Lowercase letters, digits and hyphens, e.g. deploy-check."
                    },
                    "description": {
                        "type": "string",
                        "description": "One or two sentences: what the skill does and when to use it."
                    },
                    "body": { "type": "string", "description": BODY_DESCRIPTION },
                    "needs": needs,
                    "builds_on": builds_on,
                    "where": {
                        "type": "string",
                        "enum": ["user", "project"],
                        "description": "'project' saves it in this repo's .agents/skills/ for everyone working on it; 'user' (the default) keeps it to this user."
                    }
                },
                "required": ["name", "description", "body"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "create_skill".into(),
            family: "skills".into(),
            deferred_on_lean: true,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output(write_skill(ctx, &args, false).await)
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
        let (needs, builds_on) = metadata_properties(true);
        ToolDefinition::function(
            "update_skill",
            "Replace an existing skill's instructions, and optionally its description, needs or \
             the skill it builds on. Use only when the user asks for a skill to be changed. The \
             user reviews the change before it is saved.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The skill to change." },
                    "description": {
                        "type": "string",
                        "description": "A new description. Leave it out to keep the current one."
                    },
                    "body": {
                        "type": "string",
                        "description": format!("{BODY_DESCRIPTION} Replaces the current instructions in full.")
                    },
                    "needs": needs,
                    "builds_on": builds_on
                },
                "required": ["name", "body"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "update_skill".into(),
            family: "skills".into(),
            deferred_on_lean: true,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output(write_skill(ctx, &args, true).await)
    }
}

pub struct WriteAgentsMdTool;

async fn write_agents_md(ctx: &ToolExecContext, args: &Value) -> Result<String, String> {
    let content = required(args, "content")?;
    if content.trim().is_empty() {
        return Err("content is empty: give the whole file".into());
    }
    let unsaved = |e: String| format!("nothing was saved: {e}");
    let workdir = ctx
        .workdir
        .as_deref()
        .ok_or("write_agents_md requires an active workspace folder")?;
    // What is there now is shown to the user and the model, so it must be the
    // project's own (`skills::links`).
    if one_of_many(ctx.db.as_deref(), ctx.user_db.as_ref()) {
        let root = agents_md::instructions_root(workdir);
        if root.is_some_and(|root| !links::stays_in(&root, &root.join("AGENTS.md"))) {
            return Err(unsaved("AGENTS.md links outside the project".into()));
        }
    }
    let draft = agents_md::draft(workdir).map_err(unsaved)?;
    let approved = approved_text(
        ctx,
        json!({
            "kind": "agentsMd",
            "update": draft.current.is_some(),
            "name": "AGENTS.md",
            "dir": draft.path,
            "project": true,
            "root": draft.path.parent(),
            "text": content,
            "current": draft.current,
        }),
    )
    .await?;
    let file = agents_md::save(workdir, &approved).map_err(unsaved)?;
    Ok(format!(
        "Saved {}.{}",
        file.display(),
        edited_note(&approved, content)
    ))
}

#[async_trait]
impl NativeTool for WriteAgentsMdTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "write_agents_md",
            "Write the project's AGENTS.md at its root (the repo's root, or outside a repo the \
             folder you are in), replacing the current one if there is one. Use for /init, or \
             when the user asks for AGENTS.md to be written or changed. The user reviews the text \
             before it is saved.",
            json!({
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "The whole file, in Markdown." }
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
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        output(write_agents_md(ctx, &args).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::delegates::{
        ApprovalDecision, ApprovalRequest, InteractionDelegate, ReviewEditorResponse,
        UserQuestionRequest,
    };
    use crate::tools::turn_skills::tests::{save, write_skill, Fixture};
    use std::sync::{Arc, Mutex};
    use tokio_util::sync::CancellationToken;

    /// Someone at the review editor, and what they were last shown.
    struct Reviewer {
        answer: Box<dyn Fn(&str) -> ReviewEditorResponse + Send + Sync>,
        shown: Mutex<Option<Value>>,
    }

    #[async_trait]
    impl InteractionDelegate for Reviewer {
        async fn ask_user(
            &self,
            _: UserQuestionRequest,
            _: CancellationToken,
        ) -> Result<String, String> {
            Err("not asked here".into())
        }
        async fn request_approval(
            &self,
            _: ApprovalRequest,
            _: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            Err("not asked here".into())
        }
        async fn open_review_editor(
            &self,
            req: ReviewEditorRequest,
            _: CancellationToken,
        ) -> Result<ReviewEditorResponse, String> {
            let text = req.payload["text"].as_str().unwrap().to_string();
            *self.shown.lock().unwrap() = Some(req.payload);
            Ok((self.answer)(&text))
        }
    }

    fn accepts(text: &str) -> ReviewEditorResponse {
        ReviewEditorResponse {
            accepted: true,
            payload: json!({ "text": text }),
        }
    }

    /// A turn in the fixture's repository, with `answer` at the editor.
    fn turn(
        f: &Fixture,
        answer: impl Fn(&str) -> ReviewEditorResponse + Send + Sync + 'static,
    ) -> (ToolExecContext, Arc<Reviewer>) {
        let reviewer = Arc::new(Reviewer {
            answer: Box::new(answer),
            shown: Mutex::new(None),
        });
        let mut ctx = crate::tools::native::fs::tests::ctx_for(&f.repo);
        ctx.interaction = reviewer.clone();
        ctx.db = Some(Arc::new(f.db.clone()));
        ctx.user_paths = Some(crate::scope::UserPaths {
            root: f.base.join("data"),
        });
        (ctx, reviewer)
    }

    fn read(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("SKILL.md")).unwrap()
    }

    #[tokio::test]
    async fn a_turn_without_skills_loads_and_reads_none() {
        let f = Fixture::new("native_none");
        f.user_skill("weather", "", "Steps.");
        let (mut ctx, _) = turn(&f, accepts);
        let load = json!({ "name": "weather" });
        assert!(LoadSkillTool.execute(load.clone(), &ctx).await.is_error);
        let file = json!({ "skill": "weather", "path": "a.md" });
        assert!(ReadSkillFileTool.execute(file, &ctx).await.is_error);

        ctx.skills = Some(Arc::new(f.turn(true)));
        let loaded = LoadSkillTool.execute(load, &ctx).await;
        assert!(!loaded.is_error, "{}", loaded.content);
        assert!(loaded
            .content
            .starts_with("<skill_content name=\"weather\">\nSteps.\n"));
        let e = LoadSkillTool.execute(json!({}), &ctx).await.content;
        assert_eq!(e, "Error: missing required argument 'name'");
    }

    #[tokio::test]
    async fn a_new_skill_is_labelled_and_saved_as_the_user_left_it() {
        let f = Fixture::new("native_create");
        f.user_skill("cut-video", "", "Base.");
        let (ctx, reviewer) = turn(&f, |text| accepts(&text.replace("Cut.", "Cut twice.")));
        let out = CreateSkillTool
            .execute(
                json!({
                    "name": "my-episode", "description": "My cut.", "body": "Cut.",
                    "needs": ["video"], "builds_on": "cut-video"
                }),
                &ctx,
            )
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("The user edited it before saving."));
        let text = read(&f.user_skills.join("my-episode"));
        for line in [
            "created-by: haruspex",
            "haruspex-needs: video",
            "haruspex-builds-on: cut-video",
            "Cut twice.",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        let shown = reviewer.shown.lock().unwrap().take().unwrap();
        assert_eq!(shown["project"], false);
        assert_eq!(shown["current"], Value::Null);
    }

    #[tokio::test]
    async fn a_bad_request_never_reaches_the_user() {
        let f = Fixture::new("native_bad");
        f.user_skill("mine", "", "b");
        let (ctx, reviewer) = turn(&f, accepts);
        let create = |args: Value| CreateSkillTool.execute(args, &ctx);
        for (args, why) in [
            (
                json!({ "name": "Bad Name", "description": "d", "body": "b" }),
                "not a valid skill",
            ),
            (
                json!({ "name": "mine", "description": "d", "body": "b" }),
                "use update_skill",
            ),
            (
                json!({ "name": "x", "description": "d", "body": "b", "needs": ["lasers"] }),
                "lasers",
            ),
            (
                json!({ "name": "x", "description": "d", "body": "b", "builds_on": "gone" }),
                "gone",
            ),
            (
                json!({ "name": "x", "description": "d", "body": "b", "where": "project" }),
                "trusted",
            ),
            (json!({ "name": "x", "description": "d" }), "'body'"),
        ] {
            let out = create(args).await;
            assert!(out.is_error && out.content.contains(why), "{}", out.content);
        }
        assert!(reviewer.shown.lock().unwrap().is_none());
    }

    /// Nobody could be shown it, which is no answer of the user's.
    #[tokio::test]
    async fn a_skill_nobody_can_review_is_not_called_declined() {
        let f = Fixture::new("native_no_review");
        let (mut ctx, _) = turn(&f, accepts);
        ctx.interaction = Arc::new(crate::tools::HeadlessInteractionDelegate);
        let args = json!({ "name": "tidy", "description": "Tidy.", "body": "Sweep." });
        let out = CreateSkillTool.execute(args, &ctx).await;
        assert!(out.is_error);
        assert!(
            out.content.contains("nothing was saved: there is nowhere"),
            "{}",
            out.content
        );
        assert!(!out.content.contains("declined"), "{}", out.content);
        assert!(!f.user_skills.join("tidy").exists());
    }

    #[tokio::test]
    async fn the_model_hears_why_the_user_declined() {
        let f = Fixture::new("native_declined");
        f.user_skill("mine", "", "Old.");
        let (ctx, _) = turn(&f, |_| ReviewEditorResponse {
            accepted: false,
            payload: json!({ "reason": "too long" }),
        });
        let out = UpdateSkillTool
            .execute(json!({ "name": "mine", "body": "New." }), &ctx)
            .await;
        assert!(out.is_error);
        assert!(
            out.content.ends_with("Their reason: too long"),
            "{}",
            out.content
        );
        assert!(read(&f.user_skills.join("mine")).contains("Old."));
    }

    #[tokio::test]
    async fn a_trusted_repositorys_skills_are_written_in_the_repository() {
        let f = Fixture::new("native_project");
        save(
            &f.db,
            "skills",
            json!({ "trustedRepos": { f.repo.to_string_lossy(): { "trusted": true } } }),
        );
        let (ctx, reviewer) = turn(&f, accepts);
        let args = json!({ "name": "ship", "description": "d", "body": "b", "where": "project" });
        let out = CreateSkillTool.execute(args, &ctx).await;
        assert!(!out.is_error, "{}", out.content);
        let dir = f.repo.join(".agents/skills/ship");
        assert!(read(&dir).contains("created-by: haruspex"));
        let root = |r: &Reviewer| r.shown.lock().unwrap().take().unwrap()["root"].clone();
        assert_eq!(root(&reviewer), json!(f.repo));
        // An update writes where the skill is, whatever the call says.
        let out = UpdateSkillTool
            .execute(json!({ "name": "ship", "body": "New." }), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(read(&dir).contains("New."));
        assert_eq!(root(&reviewer), json!(f.repo));
    }

    /// On a page of the desktop nobody records the skill as one the user
    /// knows, so only the turn it was approved in goes on with the project.
    #[tokio::test]
    async fn a_skill_approved_in_a_turn_leaves_it_the_project() {
        let f = Fixture::new("native_approved");
        f.repo_skill("deploy");
        f.answer(json!({ "trusted": true, "origin": null, "skills": ["deploy"] }));
        let (mut ctx, reviewer) = turn(&f, accepts);
        ctx.skills = Some(Arc::new(f.turn(true)));
        for name in ["ship", "tidy"] {
            let args = json!({ "name": name, "description": "d", "body": "b", "where": "project" });
            let out = CreateSkillTool.execute(args, &ctx).await;
            assert!(!out.is_error, "{}", out.content);
        }
        for name in ["ship", "deploy"] {
            let args = json!({ "name": name, "body": "New." });
            let out = UpdateSkillTool.execute(args, &ctx).await;
            assert!(!out.is_error, "{}", out.content);
            let dir = f.repo.join(".agents/skills").join(name);
            assert!(read(&dir).contains("New."));
            assert_eq!(find_skill_dir(&ctx, name), Some(dir));
        }
        reviewer.shown.lock().unwrap().take();

        ctx.skills = Some(Arc::new(f.turn(true)));
        assert_eq!(find_skill_dir(&ctx, "ship"), None);
        let args = json!({ "name": "more", "description": "d", "body": "b", "where": "project" });
        let out = CreateSkillTool.execute(args, &ctx).await;
        assert!(out.content.contains("no trusted repo"), "{}", out.content);
        assert!(reviewer.shown.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn a_turn_that_may_not_change_the_project_saves_only_the_users_skills() {
        let f = Fixture::new("native_read_only");
        save(
            &f.db,
            "skills",
            json!({ "trustedRepos": { f.repo.to_string_lossy(): { "trusted": true } } }),
        );
        let theirs = f.repo.join(".agents/skills");
        write_skill(&theirs, "deploy", "", "The repo's.");
        let (mut ctx, reviewer) = turn(&f, accepts);
        ctx.skills = Some(Arc::new(f.turn(false)));

        let args = json!({ "name": "ship", "description": "d", "body": "b", "where": "project" });
        let out = CreateSkillTool.execute(args, &ctx).await;
        assert!(out.content.contains("no trusted repo"), "{}", out.content);
        let args = json!({ "name": "deploy", "body": "New." });
        assert!(UpdateSkillTool.execute(args, &ctx).await.is_error);
        assert!(reviewer.shown.lock().unwrap().is_none());
        assert!(read(&theirs.join("deploy")).contains("The repo's."));

        let args = json!({ "name": "ship", "description": "d", "body": "b" });
        let out = CreateSkillTool.execute(args, &ctx).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(read(&f.user_skills.join("ship")).contains("created-by: haruspex"));
        assert!(!theirs.join("ship").exists());
    }

    #[tokio::test]
    async fn agents_md_goes_to_the_root_of_the_repository() {
        let f = Fixture::new("native_agents_md");
        let (mut ctx, reviewer) = turn(&f, accepts);
        let inside = f.repo.join("src");
        std::fs::create_dir(&inside).unwrap();
        ctx.workdir = Some(inside.clone());
        let out = WriteAgentsMdTool
            .execute(json!({ "content": "# Build\n" }), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        let file = f.repo.join("AGENTS.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Build\n");
        assert!(!inside.join("AGENTS.md").exists());
        let shown = reviewer.shown.lock().unwrap().take().unwrap();
        assert_eq!(
            (&shown["dir"], &shown["root"]),
            (&json!(file), &json!(f.repo))
        );

        let empty = WriteAgentsMdTool
            .execute(json!({ "content": " " }), &ctx)
            .await;
        assert!(empty.is_error);
        let long = "x".repeat(agents_md::MAX_BYTES + 1);
        let out = WriteAgentsMdTool
            .execute(json!({ "content": long }), &ctx)
            .await;
        assert!(out.content.contains("shorten it"), "{}", out.content);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_server_user_is_not_shown_a_file_their_agents_md_links_to() {
        let f = Fixture::new("native_agents_md_link");
        std::fs::write(f.base.join("theirs.md"), "another user's").unwrap();
        std::os::unix::fs::symlink("../theirs.md", f.repo.join("AGENTS.md")).unwrap();
        let (mut ctx, reviewer) = turn(&f, accepts);
        let write = || WriteAgentsMdTool.execute(json!({ "content": "# Build" }), &ctx);
        // On the desktop it is the user's own.
        assert!(!write().await.is_error);
        let shown = reviewer.shown.lock().unwrap().take().unwrap();
        assert_eq!(shown["current"], "another user's");

        std::fs::remove_file(f.repo.join("AGENTS.md")).unwrap();
        std::os::unix::fs::symlink("../theirs.md", f.repo.join("AGENTS.md")).unwrap();
        ctx.user_db = Some(crate::db::UserDb::open_in_memory());
        let out = WriteAgentsMdTool
            .execute(json!({ "content": "# Build" }), &ctx)
            .await;
        assert!(out.content.contains("links outside"), "{}", out.content);
        assert!(reviewer.shown.lock().unwrap().is_none());
        assert_eq!(
            std::fs::read_to_string(f.base.join("theirs.md")).unwrap(),
            "another user's"
        );
    }
}
