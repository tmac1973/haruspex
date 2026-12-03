//! Native interactive and host-capability tools (`ask_user_question`, `capture_screen`).

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput, UserQuestionRequest};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

pub struct AskUserQuestionTool;

#[async_trait]
impl NativeTool for AskUserQuestionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "ask_user_question",
            "Ask the user a clarifying question and wait for their answer.",
            json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "Question to ask the user" },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional multiple-choice options"
                    },
                    "multi_select": { "type": "boolean" }
                },
                "required": ["question"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "ask_user_question".into(),
            family: "core".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let question = match args.get("question").and_then(|v| v.as_str()) {
            Some(q) if !q.trim().is_empty() => q.to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'question'"),
        };
        let options = args
            .get("options")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let multi_select = args
            .get("multi_select")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let req = UserQuestionRequest {
            session_id: ctx.session_id.clone(),
            question,
            options,
            multi_select,
        };
        match ctx.interaction.ask_user(req, ctx.cancel.clone()).await {
            Ok(answer) => ToolOutput::ok(answer),
            Err(e) => ToolOutput::err(format!("Error: {e}")),
        }
    }
}

pub struct CaptureScreenTool;

#[async_trait]
impl NativeTool for CaptureScreenTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "capture_screen",
            "Capture a screenshot of the user's screen or active window.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Optional display or window target" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "capture_screen".into(),
            family: "screen".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let target = args.get("target").and_then(|v| v.as_str());
        match ctx.screen.capture_screen(target).await {
            Ok(shot) => ToolOutput {
                content: format!(
                    "Captured {} ({}x{})",
                    shot.description, shot.width, shot.height
                ),
                is_error: false,
                images: vec![shot.data_url],
                fetched_image_urls: Vec::new(),
                is_blocked_web_read: false,
            },
            Err(e) => ToolOutput::err(format!("Error: {e}")),
        }
    }
}

/// Native `run_command` tool for Shell turns, gated by `InteractionDelegate::request_approval`.
pub struct ShellRunCommandTool;

#[async_trait]
impl NativeTool for ShellRunCommandTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "run_command",
            "Run a shell command in the active working directory after user approval.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to run" }
                },
                "required": ["command"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "run_command".into(),
            family: "shell".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let cmd = match args.get("command").and_then(|v| v.as_str()) {
            Some(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'command'"),
        };
        let decision = ctx
            .interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "shell_command".into(),
                    title: "Run shell command".into(),
                    detail: cmd.clone(),
                    payload: json!({ "command": cmd }),
                },
                ctx.cancel.clone(),
            )
            .await;

        match decision {
            Ok(ApprovalDecision::Approved) => {
                ToolOutput::ok(format!("Approved and dispatched command: {cmd}"))
            }
            Ok(ApprovalDecision::Denied { reason }) => ToolOutput::err(format!(
                "Command denied by user{}",
                reason.map(|r| format!(": {r}")).unwrap_or_default()
            )),
            Ok(ApprovalDecision::TimedOut) => ToolOutput::err("Command approval timed out"),
            Err(e) => ToolOutput::err(format!("Approval error: {e}")),
        }
    }
}
