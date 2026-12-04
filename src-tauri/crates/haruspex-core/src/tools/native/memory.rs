//! Explicit long-term memory write tool (`remember_this`) with user approval support.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::settings::{get_section_value, SettingsSection};
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

pub struct RememberThisTool;

#[async_trait]
impl NativeTool for RememberThisTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "remember_this",
            "Save an explicit durable fact, preference, project detail, or instruction to the user's long-term memory.",
            json!({
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Concise third-person memory sentence to store" },
                    "category": {
                        "type": "string",
                        "enum": ["fact", "preference", "project", "instruction"],
                        "description": "Memory category (default: fact)"
                    }
                },
                "required": ["content"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "remember_this".into(),
            family: "memory".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err("Error: memory database unavailable");
        };
        let Some(content) = args
            .get("content")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::err("Error: missing required argument 'content'");
        };
        let category = args
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("fact");

        let (mem_enabled, confirm_writes) = get_section_value(db, SettingsSection::Integrations)
            .ok()
            .flatten()
            .map(|v| {
                (
                    v.get("memoryEnabled")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(true),
                    v.get("memoryConfirmWrites")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(true),
                )
            })
            .unwrap_or((true, true));
        if !mem_enabled {
            return ToolOutput::err("Error: Long-term memory is disabled in Settings → Memory.");
        }

        if confirm_writes {
            let decision = ctx
                .interaction
                .request_approval(
                    ApprovalRequest {
                        session_id: ctx.session_id.clone(),
                        kind: "memory".into(),
                        title: "Save to long-term memory".into(),
                        detail: content.to_string(),
                        payload: json!({
                            "content": content,
                            "category": category,
                        }),
                    },
                    ctx.cancel.clone(),
                )
                .await;
            match decision {
                Ok(ApprovalDecision::Approved) => {}
                Ok(ApprovalDecision::Denied { reason }) => {
                    return ToolOutput::err(format!(
                        "Error: user declined saving memory ({})",
                        reason.unwrap_or_else(|| "denied".into())
                    ));
                }
                Ok(ApprovalDecision::TimedOut) => {
                    return ToolOutput::err("Error: memory approval timed out");
                }
                Err(e) => return ToolOutput::err(format!("Error: {e}")),
            }
        }

        match db.insert_memory(
            content,
            category,
            &[],
            "none",
            Some(&ctx.session_id),
            "explicit",
            500,
        ) {
            Ok(id) => ToolOutput::ok(format!("Saved memory ({id}): {content}")),
            Err(e) => ToolOutput::err(format!("Error saving memory: {e}")),
        }
    }
}
