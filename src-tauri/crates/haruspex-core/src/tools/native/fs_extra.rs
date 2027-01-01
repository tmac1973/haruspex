//! Additional native filesystem tools (`fs_delete`, `fs_move`, `fs_read_image`).

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Value};

use std::path::{Path, PathBuf};

use crate::db::InstanceDb;
use crate::tools::created_files::{self, Deleted};
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::file_conflict;
use crate::tools::native::fs::{resolve_path, shown};
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile,
};

const MAX_IMAGE_READ_BYTES: usize = 16 * 1024 * 1024;

pub struct FsDeleteTool;

#[async_trait]
impl NativeTool for FsDeleteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_delete",
            "Move a file you made in this conversation to the trash, such as a draft or a duplicate. Only files you wrote here and the user has not changed since; anything else is refused. In the Shell it can remove any file or folder, after the user approves.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The file, relative to the working directory." },
                    "recursive": { "type": "boolean", "description": "Shell only: required when deleting a non-empty directory" }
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
        if let Some(refused) = tidy_refusal("fs_delete", ctx) {
            return ToolOutput::err(refused);
        }
        if let Some((db, scope)) = tidy_scope(ctx) {
            return delete_made_here(db, &scope, raw.trim(), ctx);
        }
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
            Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => {}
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
            "Move or rename a file you made in this conversation, if the user has not changed it since. In the Shell it can move any file or folder in the working directory.",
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
        if let Some(refused) = tidy_refusal("fs_move", ctx) {
            return ToolOutput::err(refused);
        }
        if let Some((db, scope)) = tidy_scope(ctx) {
            return move_made_here(db, &scope, from_raw.trim(), to_raw.trim(), ctx);
        }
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

/// Why `tool` can't run in this turn, or `None`.
pub(super) fn tidy_refusal(tool: &str, ctx: &ToolExecContext) -> Option<String> {
    if ctx.read_only {
        return Some(format!(
            "This session is read-only; {tool} can't change files."
        ));
    }
    if ctx.profile == ToolModeProfile::Guest {
        return Some(format!("{tool} isn't available here."));
    }
    None
}

/// The record a turn's files are kept in, and its scope: a chat, Code
/// session or job run. `None` for the Shell, whose deletes and moves are the
/// user's to approve.
fn tidy_scope(ctx: &ToolExecContext) -> Option<(&InstanceDb, String)> {
    let scope = created_files::scope_for(ctx.profile, &ctx.session_id)?;
    Some((ctx.db.as_deref()?, scope))
}

/// Where a delete falls back to when the system trash refuses a file.
fn set_aside_dir(path: &Path, ctx: &ToolExecContext) -> PathBuf {
    match ctx.workdir.as_deref() {
        Some(root) => root.join(created_files::SET_ASIDE),
        None => path
            .parent()
            .unwrap_or(Path::new("."))
            .join(created_files::SET_ASIDE),
    }
}

/// `fs_delete` in a chat, Code session or job: a file the turn's scope made.
fn delete_made_here(db: &InstanceDb, scope: &str, raw: &str, ctx: &ToolExecContext) -> ToolOutput {
    if raw.is_empty() {
        return ToolOutput::err("fs_delete needs a \"path\".");
    }
    let path = match resolve_path(raw, ctx.workdir.as_deref()) {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    if path.is_dir() {
        return ToolOutput::err(format!(
            "{raw} is a folder. fs_delete removes only files you made."
        ));
    }
    let deleted = created_files::delete(
        db,
        scope,
        &path,
        raw,
        &set_aside_dir(&path, ctx),
        created_files::system_trash,
    );
    if deleted.is_ok() {
        file_conflict::moved(ctx, &path, None);
    }
    match deleted {
        Ok(Deleted::Trash) => ToolOutput::ok(format!("Moved {raw} to the trash.")),
        Ok(Deleted::Folder(to)) => {
            let to = shown(&to, ctx.workdir.as_deref());
            ToolOutput::ok(format!(
                "The system trash wouldn't take {raw}, so it was moved to {to} in the working folder."
            ))
        }
        Err(e) => ToolOutput::err(e),
    }
}

/// `fs_move` in a chat, Code session or job: a file the turn's scope made.
fn move_made_here(
    db: &InstanceDb,
    scope: &str,
    from_raw: &str,
    to_raw: &str,
    ctx: &ToolExecContext,
) -> ToolOutput {
    let from = match resolve_path(from_raw, ctx.workdir.as_deref()) {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    let to = match resolve_path(to_raw, ctx.workdir.as_deref()) {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    match created_files::rename(db, scope, &from, &to, (from_raw, to_raw)) {
        Ok(()) => {
            file_conflict::moved(ctx, &from, Some(&to));
            ToolOutput::ok(format!("Moved {from_raw} -> {to_raw}"))
        }
        Err(e) => ToolOutput::err(e),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::native::fs::tests::ctx_for;
    use crate::tools::native::fs::FsWriteTextTool;
    use std::sync::Arc;

    fn ctx(dir: &Path, profile: ToolModeProfile, session: &str) -> ToolExecContext {
        let mut ctx = ctx_for(dir);
        ctx.profile = profile;
        ctx.session_id = session.into();
        ctx.db = Some(Arc::new(InstanceDb::open_in_memory()));
        ctx
    }

    async fn write(ctx: &ToolExecContext, path: &str) {
        let out = FsWriteTextTool::default()
            .execute(json!({ "path": path, "content": "draft" }), ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
    }

    #[tokio::test]
    async fn a_code_turn_may_write_a_name_again_once_its_file_moved_away() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path(), ToolModeProfile::Code, "code-move");
        write(&ctx, "a.md").await;
        let out = FsMoveTool
            .execute(json!({ "from": "a.md", "to": "b.md" }), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        write(&ctx, "a.md").await;
        let again = FsWriteTextTool::default()
            .execute(json!({ "path": "b.md", "content": "other" }), &ctx)
            .await;
        assert!(again.is_error, "the moved file is still this turn's");
    }

    #[tokio::test]
    async fn a_job_run_tidies_what_it_wrote_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path(), ToolModeProfile::Job, "job-2-run-9");
        std::fs::write(dir.path().join("mine.txt"), "the user's").unwrap();
        write(&ctx, "notes/draft.md").await;

        let out = FsMoveTool
            .execute(json!({ "from": "notes/draft.md", "to": "final.md" }), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(dir.path().join("final.md").is_file());

        let refused = FsDeleteTool
            .execute(json!({ "path": "mine.txt" }), &ctx)
            .await;
        assert!(refused.is_error);
        assert!(
            refused.content.contains("You didn't make mine.txt"),
            "{}",
            refused.content
        );
        assert!(dir.path().join("mine.txt").is_file());

        let moved_over = FsMoveTool
            .execute(json!({ "from": "final.md", "to": "mine.txt" }), &ctx)
            .await;
        assert!(moved_over.is_error);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("mine.txt")).unwrap(),
            "the user's"
        );
    }

    #[tokio::test]
    async fn another_chat_cant_tidy_a_file_and_a_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mine = ctx(dir.path(), ToolModeProfile::Chat, "c1");
        write(&mine, "a.md").await;
        let mut other = ctx_for(dir.path());
        other.session_id = "c2".into();
        other.db = mine.db.clone();
        let out = FsDeleteTool
            .execute(json!({ "path": "a.md" }), &other)
            .await;
        assert!(out.is_error);
        assert!(dir.path().join("a.md").is_file());

        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let out = FsDeleteTool.execute(json!({ "path": "sub" }), &mine).await;
        assert!(out.is_error);
        assert!(out.content.contains("is a folder"), "{}", out.content);
    }

    #[tokio::test]
    async fn a_read_only_session_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx(dir.path(), ToolModeProfile::Code, "s1");
        write(&ctx, "a.md").await;
        ctx.read_only = true;
        let out = FsMoveTool
            .execute(json!({ "from": "a.md", "to": "b.md" }), &ctx)
            .await;
        assert!(out.is_error);
        assert!(dir.path().join("a.md").is_file());
    }

    #[tokio::test]
    async fn the_shell_still_moves_any_file_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path(), ToolModeProfile::Shell, "t1");
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let out = FsMoveTool
            .execute(json!({ "from": "a.txt", "to": "b.txt" }), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(dir.path().join("b.txt").is_file());
    }
}
