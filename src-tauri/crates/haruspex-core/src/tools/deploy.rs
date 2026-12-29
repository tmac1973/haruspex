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

    /// Why `command` must be asked about: it pushes to an app whose live
    /// site shares its data with the preview, and may change that data.
    async fn push_question(&self, command: &str, caller: &DeployCaller) -> Option<String>;
}
