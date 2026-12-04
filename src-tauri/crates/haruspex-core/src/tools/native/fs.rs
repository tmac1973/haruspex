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

/// Resolve `path` to where the operating system would put it, even when its
/// last components do not exist yet.
///
/// The nearest ancestor that exists is canonicalized, so a link anywhere in
/// the prefix (`ws/link/new.txt`, `link -> ~/.ssh`) is followed before the
/// caller checks containment. "Exists" is asked without following links: a
/// link whose target is missing still exists as a link, and a write through it
/// would create that target wherever it points, so such a path is refused.
fn resolve_with_existing_ancestor(path: &Path) -> Result<PathBuf, String> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Ok(canon);
    }
    let cannot_resolve = || format!("Error: cannot resolve path '{}'", path.display());
    let normalized = normalize_lexical(path);
    let mut existing = normalized.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while existing.symlink_metadata().is_err() {
        tail.push(
            existing
                .file_name()
                .ok_or_else(cannot_resolve)?
                .to_os_string(),
        );
        existing = existing.parent().ok_or_else(cannot_resolve)?;
    }
    let mut resolved = std::fs::canonicalize(existing).map_err(|_| {
        format!(
            "Error: '{}' is a link to something that does not exist",
            existing.display()
        )
    })?;
    for seg in tail.into_iter().rev() {
        resolved.push(seg);
    }
    Ok(resolved)
}

/// System directories no remote client works in.
#[cfg(unix)]
const SYSTEM_DIRS: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/root", "/run", "/bin", "/sbin", "/lib", "/lib64",
    "/usr", "/var",
];

/// Folders under the home directory that hold credentials.
const CREDENTIAL_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".config/gcloud",
];

/// Check a working directory a Remote control client asked for, and return it
/// canonicalized. A workspace bounds what the file tools reach, so it has to
/// be a project folder: not a filesystem root or a top-level folder, not a
/// system or credential directory, not the home directory or anything above
/// it, and not the app's own data (`data_dir`) or a folder holding it.
pub fn validate_remote_workdir(raw: &str, data_dir: &Path) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Error: working directory must not be empty".into());
    }
    let refuse = |why: &str| {
        Err(format!(
            "Error: '{trimmed}' cannot be a remote working directory: {why}"
        ))
    };
    let canon = std::fs::canonicalize(trimmed)
        .map_err(|e| format!("Error: working directory '{trimmed}' is invalid: {e}"))?;
    if !canon.is_dir() {
        return refuse("it is not a directory");
    }
    // `/`, `C:\`, and one level down: `/home`, `/tmp`, `C:\Users`.
    if canon.parent().and_then(Path::parent).is_none() {
        return refuse("pick a project folder, not a top-level one");
    }
    #[cfg(unix)]
    if SYSTEM_DIRS.iter().any(|dir| canon.starts_with(dir)) {
        return refuse("it is a system directory");
    }
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        let home = std::fs::canonicalize(&home).unwrap_or(home);
        if home.starts_with(&canon) {
            return refuse("it is the home directory or holds it; pick a project folder");
        }
        if CREDENTIAL_DIRS
            .iter()
            .any(|dir| canon.starts_with(home.join(dir)))
        {
            return refuse("it holds credentials");
        }
    }
    let data_dir = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if canon.starts_with(&data_dir) || data_dir.starts_with(&canon) {
        return refuse("it holds Haruspex's own data");
    }
    Ok(canon)
}

pub(crate) fn resolve_path(raw: &str, workdir: Option<&Path>) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("Error: 'path' must not be empty".into());
    }
    let Some(base) = workdir else {
        return Err(
            "Error: a working directory must be configured before filesystem tools can access files"
                .into(),
        );
    };
    let canon_base = std::fs::canonicalize(base)
        .map_err(|e| format!("Error: workspace root '{}' is invalid: {e}", base.display()))?;
    if canon_base.parent().is_none() {
        return Err("Error: filesystem root cannot be used as a workspace root".into());
    }
    let candidate = PathBuf::from(raw);
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        canon_base.join(candidate)
    };
    let resolved = resolve_with_existing_ancestor(&joined)?;
    if !resolved.starts_with(&canon_base) {
        return Err(format!(
            "Error: path '{}' escapes the workspace root '{}'",
            raw,
            canon_base.display()
        ));
    }
    Ok(resolved)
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
                    "old_str": { "type": "string", "description": "Exact text to replace" },
                    "new_str": { "type": "string", "description": "Replacement text" },
                    "old_text": { "type": "string", "description": "Alias for old_str" },
                    "new_text": { "type": "string", "description": "Alias for new_str" }
                },
                "required": ["path"]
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
        let old_text = match args
            .get("old_str")
            .or_else(|| args.get("old_text"))
            .and_then(|v| v.as_str())
        {
            Some(s) => s,
            None => return ToolOutput::err("Error: missing required argument 'old_str'"),
        };
        let new_text = match args
            .get("new_str")
            .or_else(|| args.get("new_text"))
            .and_then(|v| v.as_str())
        {
            Some(s) => s,
            None => return ToolOutput::err("Error: missing required argument 'new_str'"),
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
            Ok(()) => ToolOutput::ok(format!("Edited {path_str}")),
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
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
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

        // No workdir -> refused even for absolute paths.
        let mut no_wd_ctx = ctx_for(&dir);
        no_wd_ctx.workdir = None;
        let no_wd = FsReadTextTool
            .execute(
                json!({ "path": dir.join("notes.txt").to_string_lossy() }),
                &no_wd_ctx,
            )
            .await;
        assert!(
            no_wd.is_error,
            "fs tool must fail closed when workdir is None"
        );

        // Symlink inside workspace pointing outside -> writing a non-existent child is blocked.
        #[cfg(unix)]
        {
            let outside = std::env::temp_dir().join(format!("hsp-fs-out-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&outside).unwrap();
            let link_path = dir.join("escape-link");
            std::os::unix::fs::symlink(&outside, &link_path).unwrap();
            let sym_write = FsWriteTextTool
                .execute(
                    json!({ "path": "escape-link/pwned.txt", "content": "nope" }),
                    &ctx,
                )
                .await;
            assert!(
                sym_write.is_error,
                "writing through symlink to outside dir must be rejected"
            );
            assert!(!outside.join("pwned.txt").exists());

            // A link to a file that does not exist yet: the write would create it.
            let dangling = dir.join("dangling-link");
            std::os::unix::fs::symlink(outside.join("created.txt"), &dangling).unwrap();
            for path in ["dangling-link", "dangling-link/child.txt"] {
                let out = FsWriteTextTool
                    .execute(json!({ "path": path, "content": "nope" }), &ctx)
                    .await;
                assert!(out.is_error, "{path}: {}", out.content);
            }
            assert!(!outside.join("created.txt").exists());
            let _ = std::fs::remove_dir_all(&outside);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_remote_working_directory_has_to_be_a_project_folder() {
        let data = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let refused = |path: &Path| {
            validate_remote_workdir(&path.to_string_lossy(), data.path()).unwrap_err()
        };

        assert!(validate_remote_workdir(&project.path().to_string_lossy(), data.path()).is_ok());
        for top_level in ["/", "/tmp", "/home", "/opt"] {
            if Path::new(top_level).is_dir() {
                assert!(
                    refused(Path::new(top_level)).contains("top-level"),
                    "{top_level}"
                );
            }
        }
        assert!(refused(Path::new("/usr/bin")).contains("system directory"));
        // The app's own data, a folder inside it, and a folder holding it.
        assert!(refused(data.path()).contains("own data"));
        let inside = data.path().join("python");
        std::fs::create_dir(&inside).unwrap();
        assert!(refused(&inside).contains("own data"));
        let holder = tempfile::tempdir().unwrap();
        let nested_data = holder.path().join("app-data");
        std::fs::create_dir(&nested_data).unwrap();
        assert!(
            validate_remote_workdir(&holder.path().to_string_lossy(), &nested_data)
                .unwrap_err()
                .contains("own data")
        );
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            if home.is_dir() && home.parent().and_then(Path::parent).is_some() {
                assert!(refused(&home).contains("home directory"));
            }
        }
    }
}
