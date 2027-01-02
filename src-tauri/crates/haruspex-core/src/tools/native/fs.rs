//! Native filesystem tools (`fs_read_text`, `fs_write_text`, `fs_edit_text`, `fs_list_dir`).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::python_lint::{diagnostics_for, PythonLinterSlot};
use crate::text_edit::{apply_edit, like_existing};
use crate::tools::created_files;
use crate::tools::delegates::ToolOutput;
use crate::tools::file_conflict;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

/// System directories no remote client works in.
#[cfg(unix)]
const SYSTEM_DIRS: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/root", "/run", "/bin", "/sbin", "/lib", "/lib64",
    "/usr", "/var", // macOS's own.
    "/System", "/Library",
];

/// `canon` as the folder rules name it. On macOS `/etc`, `/var` and `/tmp`
/// are links into `/private`, so a canonical path never starts with them;
/// and each user's temp folder, where a project may be as in `/tmp`, is
/// `/var/folders/<x>/<y>/T`.
fn as_ruled(canon: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Ok(rest) = canon.strip_prefix("/private") {
        return match rest.strip_prefix("var/folders") {
            Ok(temp) if temp.components().count() > 3 => Path::new("/tmp").join(temp),
            _ => Path::new("/").join(rest),
        };
    }
    canon.to_path_buf()
}

/// Folders under the home directory that hold credentials.
const CREDENTIAL_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".config/gcloud",
];

/// Whether `canon` is in one of `roots`, or in the `-worktrees` folder
/// beside one, where Code puts a repository's worktrees: a server
/// user's folders (`crate::workspaces`). `canon` is canonical.
pub fn inside_folders(canon: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        let worktrees = root.file_name().map(|name| {
            let mut name = name.to_os_string();
            name.push("-worktrees");
            root.with_file_name(name)
        });
        canon.starts_with(&root) || worktrees.is_some_and(|w| canon.starts_with(w))
    })
}

/// Check the folder a Remote control client asked for a new project `name`
/// in, and return it canonicalized. It is one [`validate_remote_workdir`]
/// allows, or the home directory: that is no workspace itself, but a project
/// in it is. No hidden name there, which could be another program's folder.
pub fn validate_remote_parent(raw: &str, name: &str, data_dir: &Path) -> Result<PathBuf, String> {
    let refused = match validate_remote_workdir(raw, data_dir) {
        Ok(canon) => return Ok(canon),
        Err(refused) => refused,
    };
    let canon = std::fs::canonicalize(raw.trim()).map_err(|_| refused.clone())?;
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .and_then(|home| std::fs::canonicalize(home).ok());
    let top_level = as_ruled(&canon).parent().and_then(Path::parent).is_none();
    if home.as_ref() != Some(&canon) || top_level {
        return Err(refused);
    }
    if name.trim().starts_with('.') {
        return Err("A project in the home folder can't start with a dot.".into());
    }
    Ok(canon)
}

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
    let ruled = as_ruled(&canon);
    // `/`, `C:\`, and one level down: `/home`, `/tmp`, `C:\Users`.
    if ruled.parent().and_then(Path::parent).is_none() {
        return refuse("pick a project folder, not a top-level one");
    }
    #[cfg(unix)]
    if SYSTEM_DIRS.iter().any(|dir| ruled.starts_with(dir)) {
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

/// A resolved path as the model should see it: relative to a WSL session's
/// root (its share is no path the model can use), else as it is.
pub(crate) fn shown(path: &Path, workdir: Option<&Path>) -> String {
    workdir
        .and_then(|w| crate::wsl_path::share_display(w, path))
        .unwrap_or_else(|| path.display().to_string())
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
    // A WSL session's folder, as its distro's share: checked as Linux paths,
    // with links resolved inside the distro.
    if let Some((distro, root)) = crate::wsl_path::parse_wsl_unc(&base.to_string_lossy()) {
        let resolved = if crate::path_util::folder_unconfined() {
            crate::wsl_path::resolve_in_distro(&distro, &root, raw)
        } else {
            crate::wsl_path::resolve_in_share(&distro, &root, raw)
        };
        return resolved.map_err(|e| {
            if e == crate::wsl_path::ESCAPES {
                format!("Error: {e}: '{raw}' is outside '{root}'")
            } else {
                format!("Error: {e}")
            }
        });
    }
    let canon_base = std::fs::canonicalize(base)
        .map_err(|e| format!("Error: workspace root '{}' is invalid: {e}", base.display()))?;
    if canon_base.parent().is_none() {
        return Err("Error: filesystem root cannot be used as a workspace root".into());
    }
    crate::path_util::resolve_within(&canon_base, raw).map_err(|e| {
        if e == crate::path_util::ESCAPES_WORKDIR {
            // As the user knows the folder: no `\\?\` from canonicalize.
            let root = crate::file_util::strip_verbatim(&canon_base);
            format!("Error: {e}: '{raw}' is outside '{}'", root.display())
        } else {
            format!("Error: {e}")
        }
    })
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
            Err(e) => {
                return ToolOutput::err(format!(
                    "Error reading {}: {e}",
                    shown(&path, ctx.workdir.as_deref())
                ))
            }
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
            // A model may send the range backwards: say so, don't slice it.
            if e < s {
                return ToolOutput::err(format!(
                    "Error: end_line {} is before start_line {}; the file has {} lines.",
                    end.unwrap_or(0),
                    s + 1,
                    lines.len()
                ));
            }
            return ToolOutput::ok(lines[s..e].join("\n"));
        }
        ToolOutput::ok(text)
    }
}

/// Writes a whole file. A `.py` file's result carries the host linter's
/// findings (`python_lint`).
#[derive(Default)]
pub struct FsWriteTextTool {
    lint: PythonLinterSlot,
}

impl FsWriteTextTool {
    pub fn new(lint: PythonLinterSlot) -> Self {
        Self { lint }
    }
}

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
        if let Some(why) = file_conflict::repeat_refusal(ctx, path_str, &path) {
            return ToolOutput::err(format!("Error: {why}"));
        }
        let file_conflict::Destination {
            target: path, note, ..
        } = match file_conflict::settle(ctx, path_str, path, |name| {
            resolve_path(name, ctx.workdir.as_deref())
        })
        .await
        {
            Ok(to) => to,
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        };
        let content = like_existing(&path, content.to_string());
        if let Some(parent) = path.parent() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return ToolOutput::err(format!(
                    "Error creating {}: {e}",
                    shown(parent, ctx.workdir.as_deref())
                ));
            }
        }
        let scope = created_files::scope_for(ctx.profile, &ctx.session_id);
        let written = created_files::track_write(
            ctx.db.as_deref(),
            scope.as_deref(),
            &path,
            tokio::fs::write(&path, content.as_bytes()),
        )
        .await;
        match written {
            Ok(()) => {
                file_conflict::wrote(ctx, &path);
                let shown = shown(&path, ctx.workdir.as_deref());
                let diags = diagnostics_for(&self.lint, &path, &shown).await;
                let note = note.map(|n| format!("\n{n}")).unwrap_or_default();
                ToolOutput::ok(format!(
                    "Wrote {} bytes to {shown}{diags}{note}",
                    content.len()
                ))
            }
            Err(e) => ToolOutput::err(format!(
                "Error writing {}: {e}",
                shown(&path, ctx.workdir.as_deref())
            )),
        }
    }
}

/// Replaces one snippet in a file. A `.py` file's result carries the host
/// linter's findings, as [`FsWriteTextTool`]'s does.
#[derive(Default)]
pub struct FsEditTextTool {
    lint: PythonLinterSlot,
}

impl FsEditTextTool {
    pub fn new(lint: PythonLinterSlot) -> Self {
        Self { lint }
    }
}

/// An edit's path, old text and new text, or an error naming every one that
/// is missing. `old_text` and `new_text` are still taken, but the schema
/// doesn't offer them: with two names for each, neither could be required,
/// and a model sent only the path (#2266).
fn edit_args(args: &Value) -> Result<(&str, &str, &str), String> {
    let text = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| args.get(*name).and_then(Value::as_str))
    };
    let path = text(&["path"]);
    let old = text(&["old_str", "old_text"]);
    let new = text(&["new_str", "new_text"]);
    if let (Some(path), Some(old), Some(new)) = (path, old, new) {
        return Ok((path, old, new));
    }
    let missing: Vec<&str> = [("'path'", path), ("'old_str'", old), ("'new_str'", new)]
        .into_iter()
        .filter_map(|(name, value)| value.is_none().then_some(name))
        .collect();
    let plural = if missing.len() > 1 { "s" } else { "" };
    let delete = if new.is_none() {
        " To delete old_str, send new_str as an empty string."
    } else {
        ""
    };
    Err(format!(
        "Error: missing required argument{plural} {}. Nothing was changed. Send path, old_str and \
         new_str together in one call.{delete}",
        missing.join(", ")
    ))
}

#[async_trait]
impl NativeTool for FsEditTextTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fs_edit_text",
            "Replace a snippet in an existing text file. old_str must match exactly one place in it.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to edit" },
                    "old_str": { "type": "string", "description": "Exact text to replace, with enough around it to be unique" },
                    "new_str": { "type": "string", "description": "Replacement text; empty to delete old_str" }
                },
                "required": ["path", "old_str", "new_str"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fs_edit_text".into(),
            family: "fs".into(),
            deferred_on_lean: false,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let (path_str, old_text, new_text) = match edit_args(&args) {
            Ok(found) => found,
            Err(e) => return ToolOutput::err(e),
        };
        let path = match resolve_path(path_str, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let existing = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) => {
                return ToolOutput::err(format!(
                    "Error reading {}: {e}",
                    shown(&path, ctx.workdir.as_deref())
                ))
            }
        };
        let updated = match apply_edit(&existing, old_text, new_text, path_str) {
            Ok(edit) => edit.new_content,
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        };
        let scope = created_files::scope_for(ctx.profile, &ctx.session_id);
        let written = created_files::track_write(
            ctx.db.as_deref(),
            scope.as_deref(),
            &path,
            tokio::fs::write(&path, updated.as_bytes()),
        )
        .await;
        match written {
            Ok(()) => {
                file_conflict::edited(ctx, &path);
                let shown = shown(&path, ctx.workdir.as_deref());
                let diags = diagnostics_for(&self.lint, &path, &shown).await;
                ToolOutput::ok(format!("Edited {path_str}{diags}"))
            }
            Err(e) => ToolOutput::err(format!(
                "Error writing {}: {e}",
                shown(&path, ctx.workdir.as_deref())
            )),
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
            Err(e) => {
                return ToolOutput::err(format!(
                    "Error reading {}: {e}",
                    shown(&path, ctx.workdir.as_deref())
                ))
            }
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
pub(crate) mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    pub(crate) fn ctx_for(dir: &Path) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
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
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn a_python_write_or_edit_carries_the_linters_findings() {
        use crate::python_lint::tests::{diag, slot_with};
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let lint = slot_with(vec![diag("F821", 2)]);

        let w = FsWriteTextTool::new(lint.clone())
            .execute(json!({ "path": "a.py", "content": "x = 1\n" }), &ctx)
            .await;
        assert!(!w.is_error, "{}", w.content);
        assert!(w.content.starts_with("Wrote 6 bytes to "), "{}", w.content);
        assert!(
            w.content.contains("a.py\n\n<diagnostics file=\""),
            "{}",
            w.content
        );
        assert!(w.content.contains("F821 [2:5]"), "{}", w.content);

        let e = FsEditTextTool::new(lint.clone())
            .execute(
                json!({ "path": "a.py", "old_str": "1", "new_str": "2" }),
                &ctx,
            )
            .await;
        assert!(
            e.content.starts_with("Edited a.py\n\n<diagnostics"),
            "{}",
            e.content
        );

        let md = FsWriteTextTool::new(lint)
            .execute(json!({ "path": "a.md", "content": "# hi" }), &ctx)
            .await;
        assert!(
            md.content.starts_with("Wrote 4 bytes to "),
            "{}",
            md.content
        );
        assert!(!md.content.contains("<diagnostics"), "{}", md.content);
    }

    #[tokio::test]
    async fn a_chat_asks_before_it_replaces_a_file() {
        use crate::tools::delegates::FileConflictDecision::{KeepBoth, KeepExisting, Overwrite};
        use crate::tools::file_conflict::tests::Person;
        for (turn, answer, old, beside) in [
            ("cancel", KeepExisting, "mine\n", None),
            ("both", KeepBoth, "mine\n", Some("new\n")),
            ("over", Overwrite, "new\n", None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("sub")).unwrap();
            let file = dir.path().join("sub/notes.md");
            std::fs::write(&file, "mine\n").unwrap();
            let person = Person::who(answer.clone());
            let mut ctx = ctx_for(dir.path());
            ctx.turn_id = turn.into();
            ctx.interaction = person.clone();
            let args = json!({ "path": "sub/notes.md", "content": "new\n" });
            let write = FsWriteTextTool::default();

            let out = write.execute(args.clone(), &ctx).await;
            assert_eq!(out.is_error, answer == KeepExisting, "{}", out.content);
            assert_eq!(*person.asked.lock().unwrap(), ["sub/notes.md"]);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), old);
            let copy = std::fs::read_to_string(dir.path().join("sub/notes-2.md")).ok();
            assert_eq!(copy.as_deref(), beside);
            assert_eq!(out.content.contains("Keep both"), answer == KeepBoth);

            // What this answer wrote, it may write again; the next one asks.
            if answer == Overwrite {
                write.execute(args.clone(), &ctx).await;
                assert_eq!(person.asked.lock().unwrap().len(), 1);
                ctx.turn_id = "next".into();
                write.execute(args, &ctx).await;
                assert_eq!(person.asked.lock().unwrap().len(), 2);
            }
        }
    }

    #[tokio::test]
    async fn a_code_turn_writes_a_file_whole_again_only_after_a_check_or_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx_for(dir.path());
        ctx.profile = crate::tools::ToolModeProfile::Code;
        ctx.session_id = "code-rewrite".into();
        std::fs::write(dir.path().join("a.py"), "theirs\n").unwrap();
        async fn write(ctx: &ToolExecContext, text: &str) -> bool {
            let args = json!({ "path": "a.py", "content": text });
            let out = FsWriteTextTool::default().execute(args, ctx).await;
            let on_disk = std::fs::read_to_string(ctx.workdir.as_ref().unwrap().join("a.py"));
            assert_eq!(on_disk.unwrap() == text, !out.is_error, "{}", out.content);
            if out.is_error {
                assert!(out.content.contains("already written in this turn"));
                assert!(out.content.contains("fs_edit_text"), "{}", out.content);
                assert!(out.content.contains("run_command"), "{}", out.content);
            }
            !out.is_error
        }
        // A command before the first write earns nothing.
        file_conflict::checked(&ctx);
        assert!(write(&ctx, "1\n").await, "the first may replace a file");
        assert!(!write(&ctx, "2\n").await);

        file_conflict::checked(&ctx);
        assert!(write(&ctx, "3\n").await);
        assert!(
            !write(&ctx, "4\n").await,
            "each rewrite needs its own check"
        );

        let edit = json!({ "path": "a.py", "old_str": "3", "new_str": "5" });
        FsEditTextTool::default().execute(edit, &ctx).await;
        assert!(write(&ctx, "6\n").await);
        assert!(!write(&ctx, "7\n").await);

        ctx.turn_id = "next".into();
        assert!(write(&ctx, "8\n").await);

        // A job's coding turn has nobody to steer it, and keeps its own rules.
        ctx.session_id = "job-1-run-2".into();
        assert!(write(&ctx, "9\n").await);
        assert!(write(&ctx, "10\n").await);
    }

    #[tokio::test]
    async fn an_edit_that_fits_several_places_changes_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.ini");
        let text = "[staging]\ndebug = true\n[production]\ndebug = true\n";
        std::fs::write(&file, text).unwrap();
        let ctx = ctx_for(dir.path());
        let edit = |old: &'static str| {
            let ctx = &ctx;
            async move {
                let args = json!({ "path": "app.ini", "old_str": old, "new_str": "debug = false" });
                FsEditTextTool::default().execute(args, ctx).await
            }
        };
        let twice = edit("debug = true").await;
        assert!(twice.is_error && twice.content.contains("appears 2 times"));
        assert!(edit("").await.is_error);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        let one = edit("[production]\ndebug = true").await;
        assert!(!one.is_error, "{}", one.content);
    }

    #[tokio::test]
    async fn writes_and_edits_keep_windows_line_endings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        let mut ctx = ctx_for(dir.path());
        ctx.profile = crate::tools::ToolModeProfile::Code;
        let on_disk = || std::fs::read_to_string(&file).unwrap();

        std::fs::write(&file, "\u{FEFF}one\r\ntwo\r\n").unwrap();
        FsWriteTextTool::default()
            .execute(json!({ "path": "a.txt", "content": "one\n2\n" }), &ctx)
            .await;
        assert_eq!(on_disk(), "\u{FEFF}one\r\n2\r\n");

        // The text a ranged read shows is what an edit is given.
        std::fs::write(&file, "one\r\ntwo\r\nend\r\n").unwrap();
        let seen = FsReadTextTool
            .execute(
                json!({ "path": "a.txt", "start_line": 1, "end_line": 2 }),
                &ctx,
            )
            .await;
        let out = FsEditTextTool::default()
            .execute(
                json!({ "path": "a.txt", "old_str": seen.content, "new_str": "1\n2\n3" }),
                &ctx,
            )
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(on_disk(), "1\r\n2\r\n3\r\nend\r\n");
    }

    #[tokio::test]
    async fn a_backwards_line_range_is_refused_not_sliced() {
        let dir = std::env::temp_dir().join(format!("hsp-fs-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let text: String = (1..=120).map(|n| format!("line {n}\n")).collect();
        std::fs::write(dir.join("long.txt"), text).unwrap();
        let ctx = ctx_for(&dir);
        let read = |args: Value| {
            let ctx = &ctx;
            async move { FsReadTextTool.execute(args, ctx).await }
        };

        let backwards =
            read(json!({ "path": "long.txt", "start_line": 100, "end_line": 60 })).await;
        assert!(backwards.is_error, "{}", backwards.content);
        assert!(backwards.content.contains("before start_line 100"));

        let past_end =
            read(json!({ "path": "long.txt", "start_line": 200, "end_line": 300 })).await;
        assert!(!past_end.is_error, "{}", past_end.content);
        assert_eq!(past_end.content, "");

        let window = read(json!({ "path": "long.txt", "start_line": 60, "end_line": 61 })).await;
        assert_eq!(window.content, "line 60\nline 61");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_turn_let_out_of_its_folder_reads_and_writes_beside_it() {
        let project = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("cfg.txt"), "a = 1\n").unwrap();
        let ctx = ctx_for(project.path());
        let file = elsewhere.path().join("cfg.txt");
        let path = file.to_str().unwrap();

        let refused = FsReadTextTool.execute(json!({ "path": path }), &ctx).await;
        assert!(refused.is_error, "confined by default");

        crate::path_util::with_folder_unconfined(true, async {
            let r = FsReadTextTool.execute(json!({ "path": path }), &ctx).await;
            assert!(!r.is_error, "{}", r.content);
            assert!(r.content.contains("a = 1"));
            let e = FsEditTextTool::default()
                .execute(
                    json!({ "path": path, "old_text": "a = 1", "new_text": "a = 2" }),
                    &ctx,
                )
                .await;
            assert!(!e.is_error, "{}", e.content);
        })
        .await;
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a = 2\n");
    }

    #[test]
    fn an_edit_s_schema_requires_all_it_needs_under_one_name_each() {
        let parameters = FsEditTextTool::default().definition().function.parameters;
        assert_eq!(
            parameters["required"],
            json!(["path", "old_str", "new_str"])
        );
        let mut offered: Vec<&String> = parameters["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        offered.sort();
        assert_eq!(offered, ["new_str", "old_str", "path"]);
    }

    #[tokio::test]
    async fn an_edit_names_every_missing_argument_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\ntwo\n").unwrap();
        let ctx = ctx_for(dir.path());
        let edit = |args: Value| {
            let ctx = &ctx;
            async move { FsEditTextTool::default().execute(args, ctx).await }
        };

        let only_path = edit(json!({ "path": "a.txt" })).await;
        assert!(only_path.is_error);
        assert!(
            only_path
                .content
                .contains("missing required arguments 'old_str', 'new_str'."),
            "{}",
            only_path.content
        );

        let no_new = edit(json!({ "path": "a.txt", "old_str": "two\n" })).await;
        assert!(no_new.is_error);
        assert!(
            no_new
                .content
                .contains("missing required argument 'new_str'."),
            "{}",
            no_new.content
        );
        assert!(no_new.content.contains("empty string"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");

        let deleted = edit(json!({ "path": "a.txt", "old_str": "two\n", "new_str": "" })).await;
        assert!(!deleted.is_error, "{}", deleted.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");
    }

    #[tokio::test]
    async fn fs_tools_write_read_edit_list_and_block_traversal() {
        let dir = std::env::temp_dir().join(format!("hsp-fs-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = ctx_for(&dir);

        let w = FsWriteTextTool::default()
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

        let e = FsEditTextTool::default()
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
            let sym_write = FsWriteTextTool::default()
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
                let out = FsWriteTextTool::default()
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
    fn a_wsl_session_resolves_paths_as_linux_paths_through_its_share() {
        let share = PathBuf::from(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        let wd = Some(share.as_path());
        let inside = resolve_path("src/main.rs", wd).unwrap();
        assert_eq!(
            inside,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\tim\proj\src\main.rs")
        );
        assert_eq!(shown(&inside, wd), "src/main.rs");
        // An absolute Linux path inside the root is the same file.
        assert_eq!(
            resolve_path("/home/tim/proj/src/main.rs", wd).unwrap(),
            inside
        );
        for outside in [
            "../other",
            "/etc/passwd",
            r"C:\Windows\win.ini",
            "/home/tim/projx",
        ] {
            let err = resolve_path(outside, wd).unwrap_err();
            assert!(err.contains("outside '/home/tim/proj'"), "{outside}: {err}");
        }
    }

    #[test]
    fn a_refusal_names_the_folder_as_the_user_knows_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::file_util::strip_verbatim(&std::fs::canonicalize(dir.path()).unwrap());
        for outside in ["../x.txt", "~/x.txt"] {
            let err = resolve_path(outside, Some(dir.path())).unwrap_err();
            assert!(
                err.ends_with(&format!("'{outside}' is outside '{}'", root.display())),
                "{err}"
            );
            assert!(!err.contains(r"\\?\"), "{err}");
        }
    }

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
                // macOS keeps `/home` in `/System/Volumes/Data`.
                let why = if cfg!(target_os = "macos") && top_level == "/home" {
                    "system directory"
                } else {
                    "top-level"
                };
                assert!(refused(Path::new(top_level)).contains(why), "{top_level}");
            }
        }
        // The system folders are Unix ones (`SYSTEM_DIRS`).
        #[cfg(unix)]
        assert!(refused(Path::new("/usr/bin")).contains("system directory"));
        #[cfg(target_os = "macos")]
        for link in ["/etc/ssh", "/var/log", "/var/folders", "/private/etc/ssh"] {
            assert!(
                refused(Path::new(link)).contains("system directory"),
                "{link}"
            );
        }
        #[cfg(target_os = "macos")]
        assert!(refused(Path::new("/etc")).contains("top-level"));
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
                // A project in it is fine, a hidden folder isn't.
                let new = |name| validate_remote_parent(&home.to_string_lossy(), name, data.path());
                assert_eq!(new("game").unwrap(), std::fs::canonicalize(&home).unwrap());
                assert!(new(" .ssh").unwrap_err().contains("dot"));
            }
        }
        // Whatever else is no workspace takes no new project either.
        let new =
            |path: &Path| validate_remote_parent(&path.to_string_lossy(), "game", data.path());
        assert!(new(project.path()).is_ok());
        assert!(new(Path::new("/")).is_err());
        assert!(new(data.path()).unwrap_err().contains("own data"));
        assert!(new(&data.path().join("none")).is_err());
    }
}
