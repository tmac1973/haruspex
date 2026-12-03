//! Native filesystem tools (`fs_read_text`, `fs_write_text`, `fs_edit_text`, `fs_list_dir`).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_path(raw: &str, workdir: Option<&Path>) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("Error: 'path' must not be empty".into());
    }
    let candidate = PathBuf::from(raw);
    if let Some(base) = workdir {
        let canon_base = std::fs::canonicalize(base).unwrap_or_else(|_| normalize_lexical(base));
        let joined = if candidate.is_absolute() {
            candidate
        } else {
            canon_base.join(candidate)
        };
        let resolved =
            std::fs::canonicalize(&joined).unwrap_or_else(|_| normalize_lexical(&joined));
        if !resolved.starts_with(&canon_base) {
            return Err(format!(
                "Error: path '{}' escapes the workspace root '{}'",
                raw,
                canon_base.display()
            ));
        }
        Ok(resolved)
    } else if candidate.is_absolute() {
        Ok(candidate)
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(candidate))
            .map_err(|e| format!("Error resolving working directory: {e}"))
    }
}

pub struct FsReadTextTool;

#[async_trait]
impl NativeTool for FsReadTextTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_read_text",
            "Read a UTF-8 text file from disk.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to read" },
                    "start_line": { "type": "integer", "description": "Optional 1-based start line" },
                    "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line" }
                },
                "required": ["path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_read_text".into(),
            family: "fs".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let path_str = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolOutput::err("Error: missing required argument 'path'"),
        };
        let path = match resolve_path(path_str, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(format!("Error reading {}: {e}", path.display())),
        };
        let start = args
            .get("start_line")
            .and_then(|v| v.as_u64())
            .map(|n| n.saturating_sub(1) as usize);
        let end = args
            .get("end_line")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        if start.is_some() || end.is_some() {
            let lines: Vec<&str> = text.lines().collect();
            let s = start.unwrap_or(0).min(lines.len());
            let e = end.unwrap_or(lines.len()).min(lines.len());
            return ToolOutput::ok(lines[s..e].join("\n"));
        }
        ToolOutput::ok(text)
    }
}

pub struct FsWriteTextTool;

#[async_trait]
impl NativeTool for FsWriteTextTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_write_text",
            "Write UTF-8 text content to a file, creating parent directories if needed.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Destination file path" },
                    "content": { "type": "string", "description": "Full UTF-8 content to write" }
                },
                "required": ["path", "content"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_write_text".into(),
            family: "fs".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let path_str = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolOutput::err("Error: missing required argument 'path'"),
        };
        let content = match args.get("content").and_then(|v| v.as_str()) {
            Some(c) => c,
            None => return ToolOutput::err("Error: missing required argument 'content'"),
        };
        let path = match resolve_path(path_str, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        if let Some(parent) = path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return ToolOutput::err(format!("Error creating {}: {e}", parent.display()));
            }
        }
        match tokio::fs::write(&path, content.as_bytes()).await {
            Ok(()) => ToolOutput::ok(format!(
                "Wrote {} bytes to {}",
                content.len(),
                path.display()
            )),
            Err(e) => ToolOutput::err(format!("Error writing {}: {e}", path.display())),
        }
    }
}

pub struct FsEditTextTool;

#[async_trait]
impl NativeTool for FsEditTextTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_edit_text",
            "Replace an exact target snippet in an existing text file.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to edit" },
                    "old_text": { "type": "string", "description": "Exact text to replace" },
                    "new_text": { "type": "string", "description": "Replacement text" }
                },
                "required": ["path", "old_text", "new_text"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_edit_text".into(),
            family: "fs".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let path_str = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolOutput::err("Error: missing required argument 'path'"),
        };
        let old_text = match args.get("old_text").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolOutput::err("Error: missing required argument 'old_text'"),
        };
        let new_text = match args.get("new_text").and_then(|v| v.as_str()) {
            Some(s) => s,
            None => return ToolOutput::err("Error: missing required argument 'new_text'"),
        };
        let path = match resolve_path(path_str, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let existing = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(format!("Error reading {}: {e}", path.display())),
        };
        if !existing.contains(old_text) {
            return ToolOutput::err(format!(
                "Error: target text not found in {}",
                path.display()
            ));
        }
        let updated = existing.replacen(old_text, new_text, 1);
        match tokio::fs::write(&path, updated.as_bytes()).await {
            Ok(()) => ToolOutput::ok(format!("Updated {}", path.display())),
            Err(e) => ToolOutput::err(format!("Error writing {}: {e}", path.display())),
        }
    }
}

pub struct FsListDirTool;

#[async_trait]
impl NativeTool for FsListDirTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_list_dir",
            "List files and subdirectories in a directory.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path (defaults to workspace root)" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_list_dir".into(),
            family: "fs".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let path = match resolve_path(path_str, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let mut rd = match tokio::fs::read_dir(&path).await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Error reading {}: {e}", path.display())),
        };
        let mut entries = Vec::new();
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            let suffix = if entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
                "/"
            } else {
                ""
            };
            entries.push(format!("{name}{suffix}"));
        }
        entries.sort();
        ToolOutput::ok(entries.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn ctx_for(dir: &Path) -> ToolExecContext {
        ToolExecContext {
            session_id: "fs-test".into(),
            turn_id: "t1".into(),
            workdir: Some(dir.to_path_buf()),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn fs_tools_write_read_edit_list_and_block_traversal() {
        let dir = std::env::temp_dir().join(format!("hsp-fs-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ctx_for(&dir);

        let w = FsWriteTextTool
            .execute(
                json!({ "path": "notes.txt", "content": "hello world\n" }),
                &ctx,
            )
            .await;
        assert!(!w.is_error, "{}", w.content);

        let r = FsReadTextTool
            .execute(json!({ "path": "notes.txt" }), &ctx)
            .await;
        assert!(!r.is_error);
        assert!(r.content.contains("hello world"));

        let e = FsEditTextTool
            .execute(
                json!({ "path": "notes.txt", "old_text": "world", "new_text": "haruspex" }),
                &ctx,
            )
            .await;
        assert!(!e.is_error, "{}", e.content);

        let r2 = FsReadTextTool
            .execute(json!({ "path": "notes.txt" }), &ctx)
            .await;
        assert!(r2.content.contains("hello haruspex"));

        let ls = FsListDirTool.execute(json!({}), &ctx).await;
        assert!(!ls.is_error);
        assert!(ls.content.contains("notes.txt"));

        let escape = FsReadTextTool
            .execute(json!({ "path": "../../../etc/passwd" }), &ctx)
            .await;
        assert!(escape.is_error);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
