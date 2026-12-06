//! Additional native filesystem tools (`fs_delete`, `fs_move`, `fs_read_image`).

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Value};

use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::native::fs::{resolve_path, shown};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

const MAX_IMAGE_READ_BYTES: usize = 16 * 1024 * 1024;

pub struct FsDeleteTool;

#[async_trait]
impl NativeTool for FsDeleteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_delete",
            "Delete a file or directory inside the active workspace. Requires user approval.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File or directory path inside workspace" },
                    "recursive": { "type": "boolean", "description": "Required when deleting a non-empty directory" }
                },
                "required": ["path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_delete".into(),
            family: "files".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(raw) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'path'");
        };
        let recursive = args
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let path = match resolve_path(raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        if !path.exists() {
            return ToolOutput::err(format!(
                "Error: '{}' does not exist",
                shown(&path, ctx.workdir.as_deref())
            ));
        }
        let decision = ctx
            .interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "command".into(),
                    title: "Delete file or directory".into(),
                    detail: format!(
                        "rm {}{}",
                        if recursive { "-rf " } else { "" },
                        shown(&path, ctx.workdir.as_deref())
                    ),
                    payload: json!({ "path": path.to_string_lossy(), "recursive": recursive }),
                },
                ctx.cancel.clone(),
            )
            .await;
        match decision {
            Ok(ApprovalDecision::Approved) => {}
            Ok(ApprovalDecision::Denied { reason }) => {
                return ToolOutput::err(format!(
                    "Error: delete denied ({})",
                    reason.unwrap_or_else(|| "denied".into())
                ));
            }
            Ok(ApprovalDecision::TimedOut) => {
                return ToolOutput::err("Error: delete approval timed out")
            }
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        }
        let res = if path.is_dir() {
            if recursive {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_dir(&path)
            }
        } else {
            std::fs::remove_file(&path)
        };
        match res {
            Ok(()) => ToolOutput::ok(format!("Deleted {}", shown(&path, ctx.workdir.as_deref()))),
            Err(e) => ToolOutput::err(format!(
                "Error deleting '{}': {e}",
                shown(&path, ctx.workdir.as_deref())
            )),
        }
    }
}

pub struct FsMoveTool;

#[async_trait]
impl NativeTool for FsMoveTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_move",
            "Move or rename a file or directory within the active workspace.",
            json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "Source path" },
                    "to": { "type": "string", "description": "Destination path" }
                },
                "required": ["from", "to"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_move".into(),
            family: "files".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(from_raw) = args
            .get("from")
            .or_else(|| args.get("source"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("Error: missing required argument 'from'");
        };
        let Some(to_raw) = args
            .get("to")
            .or_else(|| args.get("destination"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("Error: missing required argument 'to'");
        };
        let from = match resolve_path(from_raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let to = match resolve_path(to_raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        if let Some(parent) = to.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ToolOutput::err(format!("Error creating parent directory: {e}"));
            }
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => ToolOutput::ok(format!(
                "Moved {} -> {}",
                shown(&from, ctx.workdir.as_deref()),
                shown(&to, ctx.workdir.as_deref())
            )),
            Err(e) => ToolOutput::err(format!("Error moving file: {e}")),
        }
    }
}

pub struct FsReadImageTool;

#[async_trait]
impl NativeTool for FsReadImageTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_read_image",
            "Read an image file (PNG, JPEG, WEBP, GIF) from the workspace so the vision model can inspect it.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Image file path inside workspace" }
                },
                "required": ["path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_read_image".into(),
            family: "files".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(raw) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'path'");
        };
        let path = match resolve_path(raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) if b.len() <= MAX_IMAGE_READ_BYTES => b,
            Ok(_) => return ToolOutput::err("Error: image exceeds 16 MB limit"),
            Err(e) => return ToolOutput::err(format!("Error reading image: {e}")),
        };
        let mime = match path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            _ => "image/png",
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let data_url = format!("data:{mime};base64,{b64}");
        ToolOutput::with_picture(
            format!(
                "Loaded image {} ({} bytes, {mime})",
                shown(&path, ctx.workdir.as_deref()),
                bytes.len()
            ),
            raw,
            data_url,
        )
    }
}
