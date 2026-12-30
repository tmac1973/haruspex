//! `deploy_push`: commit a project and push it to its App Toolchest app, for
//! someone whose git has no token to push with. The host does the work
//! ([`DeployHost::push`]); this asks the user what the host wants asked.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::deploy::{DeployCaller, DeployHost, PushAnswer, PushRequest, DEPLOY_PUSH};
use crate::tools::registry::{NativeTool, ToolExecContext, ToolMeta, DEPLOY_TOOL_FAMILY};
use crate::tools::{ApprovalDecision, ApprovalRequest, ToolDefinition, ToolOutput};

/// How often the user is asked about a branch that moves meanwhile.
const MOST_QUESTIONS: usize = 3;

pub struct DeployPushTool;

#[async_trait]
impl NativeTool for DeployPushTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            DEPLOY_PUSH,
            "Commit this project and push it to the preview of the App Toolchest app it deploys \
             to, then wait until the preview has it. Never publishes to the live site. With \
             nothing to commit, it pushes the commits that are there.",
            json!({
                "type": "object",
                "properties": {
                    "message": {
                        "type": "string",
                        "description": "The commit message."
                    },
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Files or folders to commit, relative to the project folder. Leave it out to commit every change that git doesn't ignore."
                    }
                },
                "required": ["message"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: DEPLOY_PUSH.into(),
            family: DEPLOY_TOOL_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    /// The registry runs it with its host ([`execute`]).
    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        execute(None, &args, ctx).await
    }
}

fn request(args: &Value) -> Result<PushRequest, String> {
    let message = args.get("message").and_then(Value::as_str);
    let message = message.ok_or("missing required argument 'message'")?;
    let files = match args.get("files") {
        None | Some(Value::Null) => None,
        Some(files) => Some(
            serde_json::from_value(files.clone())
                .map_err(|_| "'files' must be a list of paths".to_string())?,
        ),
    };
    Ok(PushRequest {
        message: message.to_string(),
        files,
        agreed: None,
    })
}

pub async fn execute(
    deploy: Option<&dyn DeployHost>,
    args: &Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    let Some(deploy) = deploy else {
        return ToolOutput::err("Error: nothing here can push to App Toolchest");
    };
    let mut request = match request(args) {
        Ok(request) => request,
        Err(e) => return ToolOutput::err(format!("Error: {e}")),
    };
    let caller = DeployCaller::of(ctx);
    for _ in 0..MOST_QUESTIONS {
        let answer = tokio::select! {
            answer = deploy.push(request.clone(), &caller) => answer,
            () = ctx.cancel.cancelled() => return ToolOutput::err("Error: stopped"),
        };
        match answer {
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
            Ok(PushAnswer::Pushed { said, failed: true }) => return ToolOutput::err(said),
            Ok(PushAnswer::Pushed { said, .. }) => return ToolOutput::ok(said),
            Ok(PushAnswer::Ask { why, commit }) => {
                if let Err(no) = ask(&why, &commit, &request.message, ctx).await {
                    return ToolOutput::err(format!(
                        "Error: {no} The work is committed, and nothing was pushed."
                    ));
                }
                request.agreed = Some(commit);
            }
        }
    }
    ToolOutput::err("Error: the branch kept changing, so nothing was pushed")
}

/// The user's yes to pushing `commit`. No setting skips it.
async fn ask(why: &str, commit: &str, message: &str, ctx: &ToolExecContext) -> Result<(), String> {
    if !ctx.interaction.can_answer(&ctx.session_id) {
        return Err(format!(
            "This push {why}. That needs the user's yes, and nobody is here to give it."
        ));
    }
    let short = commit.get(..10).unwrap_or(commit);
    let request = ApprovalRequest {
        session_id: ctx.session_id.clone(),
        kind: "command".into(),
        title: "Push to the preview".into(),
        detail: format!("Push commit {short}: {message}"),
        payload: json!({
            "command": format!("Push commit {short}: {message}"),
            "reasons": [why],
            "alwaysAsk": true,
            "push": true,
        }),
    };
    let asked = ctx
        .interaction
        .request_approval(request, ctx.cancel.clone());
    match asked.await {
        Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => Ok(()),
        Ok(ApprovalDecision::Denied { reason }) => Err(match reason {
            Some(reason) => format!("The user declined the push: {reason}."),
            None => "The user declined the push.".to_string(),
        }),
        Ok(ApprovalDecision::TimedOut) => Err("The question about the push timed out.".into()),
        Err(e) => Err(format!("The user couldn't be asked: {e}.")),
    }
}
