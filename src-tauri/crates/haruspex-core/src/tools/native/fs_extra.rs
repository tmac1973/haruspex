//! Additional native filesystem tools (`fs_delete`, `fs_move`, `fs_download_url`, `fs_read_image`).

use std::net::ToSocketAddrs;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Value};

use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::native::fs::resolve_path;
use crate::tools::native::python_proxy::{is_ip_allowed, PythonNetMode};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

const MAX_DOWNLOAD_BYTES: usize = 50 * 1024 * 1024;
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
            return ToolOutput::err(format!("Error: '{}' does not exist", path.display()));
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
                        path.display()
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
            Ok(()) => ToolOutput::ok(format!("Deleted {}", path.display())),
            Err(e) => ToolOutput::err(format!("Error deleting '{}': {e}", path.display())),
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
            Ok(()) => ToolOutput::ok(format!("Moved {} -> {}", from.display(), to.display())),
            Err(e) => ToolOutput::err(format!("Error moving file: {e}")),
        }
    }
}

pub struct FsDownloadUrlTool;

#[async_trait]
impl NativeTool for FsDownloadUrlTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_download_url",
            "Download a public HTTP/HTTPS URL directly into a file inside the active workspace.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Public HTTP/HTTPS URL" },
                    "path": { "type": "string", "description": "Destination file path inside workspace" }
                },
                "required": ["url", "path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_download_url".into(),
            family: "files".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(url_str) = args.get("url").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'url'");
        };
        let Some(dest_raw) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'path'");
        };
        let dest = match resolve_path(dest_raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let parsed = match url::Url::parse(url_str) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => u,
            _ => return ToolOutput::err("Error: url must be a valid http:// or https:// URL"),
        };
        let Some(host) = parsed.host_str() else {
            return ToolOutput::err("Error: URL is missing host");
        };
        let port = parsed.port_or_known_default().unwrap_or(443);
        let addrs: Vec<_> = match (host, port).to_socket_addrs() {
            Ok(iter) => iter.collect(),
            Err(e) => return ToolOutput::err(format!("Error resolving '{host}': {e}")),
        };
        if addrs.is_empty()
            || addrs
                .iter()
                .any(|sa| !is_ip_allowed(sa.ip(), PythonNetMode::Internet))
        {
            return ToolOutput::err(format!(
                "Error: refusing to download from private/loopback host '{host}'"
            ));
        }

        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("Error building HTTP client: {e}")),
        };
        let resp = match client.get(parsed).send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Error downloading URL: {e}")),
        };
        if !resp.status().is_success() {
            return ToolOutput::err(format!("Error: HTTP {}", resp.status().as_u16()));
        }
        let bytes = match resp.bytes().await {
            Ok(b) if b.len() <= MAX_DOWNLOAD_BYTES => b,
            Ok(_) => return ToolOutput::err("Error: downloaded file exceeds 50 MB limit"),
            Err(e) => return ToolOutput::err(format!("Error reading response body: {e}")),
        };
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&dest, &bytes) {
            Ok(()) => ToolOutput::ok(format!(
                "Downloaded {} bytes to {}",
                bytes.len(),
                dest.display()
            )),
            Err(e) => ToolOutput::err(format!("Error writing '{}': {e}", dest.display())),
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
        ToolOutput {
            content: format!(
                "Loaded image {} ({} bytes, {mime})",
                path.display(),
                bytes.len()
            ),
            is_error: false,
            images: vec![data_url],
            fetched_image_urls: Vec::new(),
            is_blocked_web_read: false,
        }
    }
}
