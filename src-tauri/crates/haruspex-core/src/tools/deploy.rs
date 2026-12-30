//! What a turn has to know, and ask, about the App Toolchest app its project
//! deploys to. The host (services' `app_toolchest::rules`) keeps the targets
//! and talks to the server; core puts the questions to the user.

use std::path::Path;

use async_trait::async_trait;
use serde_json::Value;

use crate::db::types::CodeLocation;
use crate::prompts::code::DeployNote;
use crate::tools::mcp::McpToolInfo;
use crate::tools::registry::ToolExecContext;

/// Whose call or turn it is, and the folder it works in.
#[derive(Clone, Debug)]
pub struct DeployCaller {
    pub session_id: String,
    pub user_id: Option<String>,
    /// None for a turn with no folder.
    pub at: Option<CodeLocation>,
}

impl DeployCaller {
    pub fn new(session_id: &str, user_id: Option<&str>, workdir: Option<&Path>) -> Self {
        let at = workdir.map(|dir| {
            let dir = dir.to_string_lossy();
            match crate::wsl_path::parse_wsl_unc(&dir) {
                Some((distro, root)) => CodeLocation {
                    wsl_distro: Some(distro),
                    root,
                },
                None => CodeLocation {
                    wsl_distro: None,
                    root: dir.into_owned(),
                },
            }
        });
        Self {
            session_id: session_id.to_string(),
            user_id: user_id.map(str::to_string),
            at,
        }
    }

    pub fn of(ctx: &ToolExecContext) -> Self {
        Self::new(&ctx.session_id, ctx.user_id(), ctx.workdir.as_deref())
    }
}

/// How a server user who isn't an admin may use one of App Toolchest's tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserTool {
    /// On an app of theirs, which its argument `app` names.
    OwnApp,
    /// It answers the same for everyone.
    Anyone,
    /// Its answer is cut down to their own apps.
    AppList,
    /// On a job a call of theirs started, which `job_id` names.
    OwnJob,
}

/// The tools of App Toolchest a server user who isn't an admin may use. Its
/// one sign-in reaches every app, so a tool that isn't here is refused: one a
/// later server adds, too.
pub fn user_tool(name: &str) -> Option<UserTool> {
    Some(match name {
        "app_status" | "app_sync_status" | "app_logs" | "app_restart" | "app_promote"
        | "app_rollback" | "app_promotions" | "app_backup" | "app_backups" | "preview_url"
        | "preview_screenshot" | "preview_console" | "pb_collections" | "pb_records"
        | "pb_migrations" | "db_query" => UserTool::OwnApp,
        "templates_list" | "template_guide" | "pb_migration_example" => UserTool::Anyone,
        "apps_list" => UserTool::AppList,
        "job_status" | "job_cancel" => UserTool::OwnJob,
        _ => return None,
    })
}

/// The tool that pushes a project for someone whose git has no token.
pub const DEPLOY_PUSH: &str = "deploy_push";

/// What [`DEPLOY_PUSH`] is to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushRequest {
    pub message: String,
    /// What to commit, from the turn's folder; None for every change.
    pub files: Option<Vec<String>>,
    /// The commit the user said yes to: it is pushed, and nothing is
    /// committed.
    pub agreed: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushAnswer {
    /// `commit` was not pushed: the user is asked first.
    Ask { why: String, commit: String },
    /// It was pushed, and this is how it went.
    Pushed { said: String, failed: bool },
}

/// What becomes of a call to a tool its catalog entry has a rule for.
#[derive(Clone, Debug, PartialEq)]
pub enum DeployRule {
    /// It runs without a question.
    Run,
    /// The user is asked, whatever they allowed before. `args` is what they
    /// are shown and what is sent.
    Ask { why: Option<String>, args: Value },
}

#[async_trait]
pub trait DeployHost: Send + Sync {
    /// The app `caller`'s project deploys to; None when it has none.
    async fn note(&self, caller: &DeployCaller) -> Option<DeployNote>;

    /// Whether `caller` may make this call at all, whichever server it is to
    /// and whether or not it only reads. An error is told to the model
    /// instead of running it.
    async fn check(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> Result<(), String>;

    /// What `caller` may read of an answer: its content, and its structured
    /// content.
    fn answer(
        &self,
        _info: &McpToolInfo,
        answer: (Value, Option<Value>),
        _caller: &DeployCaller,
    ) -> (Value, Option<Value>) {
        answer
    }

    /// What becomes of this call. An error is told to the model instead of
    /// running it.
    async fn rule(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> Result<DeployRule, String>;

    /// A call went through, with this `content`.
    fn finished(&self, _info: &McpToolInfo, _content: &Value, _caller: &DeployCaller) {}

    /// Commit the project of `caller` and push it to its app. An error says
    /// why nothing was pushed.
    async fn push(&self, _: PushRequest, _: &DeployCaller) -> Result<PushAnswer, String> {
        Err("Nothing here can push.".into())
    }

    /// Why `command` must be asked about: it pushes to an app whose live
    /// site shares its data with the preview, and may change that data.
    async fn push_question(&self, command: &str, caller: &DeployCaller) -> Option<String>;
}
