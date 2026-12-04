//! A file a Playwright tool saves at the name the model gives it.
//!
//! Playwright resolves that name against its own working folder — the
//! server's folder in the app's data, never the user's project — and refuses
//! any path outside it. A model that saved `frames.json` there can't read it
//! with its file tools, and copying it out with the shell asks the user every
//! time. So the call is sent with the name pointed at a fresh folder inside
//! the server's own (`.haruspex-saves/<id>/`), where Playwright may write, and
//! the file is then moved to the name the model asked for in the turn's
//! folder: a Code session's project, or Chat's working folder.
//!
//! The window does the same (`src/lib/agent/tools/_playwrightSave.ts`).
//! `browser_take_screenshot` is handled apart (`screenshot_name`), since its
//! picture also goes to the model.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{schema_has, McpToolInfo, MCP_TOOL_PREFIX};

/// Playwright tools that write a file at `filename` during the call. Not
/// `browser_start_video`, whose file is written when the video stops, nor
/// `browser_run_code_unsafe` and `browser_set_storage_state`, which read one.
pub const SAVING_TOOLS: &[&str] = &[
    "browser_snapshot",
    "browser_console_messages",
    "browser_evaluate",
    "browser_find",
    "browser_network_requests",
    "browser_network_request",
    "browser_pdf_save",
    "browser_storage_state",
];

/// The folder, inside the server's own, that each saved file passes through.
pub const STAGING_DIR: &str = ".haruspex-saves";

/// The name the model asked to save at, when `tool` is one that saves.
fn requested(tool: &str, args: &Value) -> Option<String> {
    if !SAVING_TOOLS.contains(&tool) {
        return None;
    }
    let name = args.get("filename")?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The name a call to `info` asks to save at; `None` for any other call.
/// Matched by tool name and its `filename` parameter rather than by catalog
/// entry, so a Playwright server added by hand behaves the same.
pub fn saved_file_name(info: &McpToolInfo, args: &Value) -> Option<String> {
    if !schema_has(info, "filename") {
        return None;
    }
    requested(&info.tool_name, args)
}

/// The file a call writes into the turn's folder, for the turn's write guard.
pub fn saved_file_target(prefixed_name: &str, args: &Value) -> Option<String> {
    let tool = prefixed_name
        .strip_prefix(MCP_TOOL_PREFIX)?
        .split_once("__")?
        .1;
    requested(tool, args)
}

/// Make a fresh folder in `server_folder` for one save; the name to send in
/// place of `filename`, relative to the server's folder. The last part of
/// `filename` is kept, since some tools read the format from its extension.
pub fn stage(server_folder: &Path, filename: &str) -> Result<String, String> {
    let base = Path::new(filename.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("saved");
    let id = uuid::Uuid::new_v4().simple().to_string();
    std::fs::create_dir_all(server_folder.join(STAGING_DIR).join(&id))
        .map_err(|e| format!("could not make a folder for the file: {e}"))?;
    Ok(format!("{STAGING_DIR}/{id}/{base}"))
}

/// Where a name from [`stage`] is on disk. Refuses any other name, so a
/// caller can't read or remove anything else in the server's folder.
pub fn staged_path(server_folder: &Path, staged: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = staged.split('/').collect();
    match parts.as_slice() {
        [dir, id, name]
            if *dir == STAGING_DIR
                && id.len() == 32
                && id.chars().all(|c| c.is_ascii_hexdigit())
                && !name.is_empty()
                && *name != "."
                && *name != ".."
                && !name.contains('\\') =>
        {
            Ok(server_folder.join(STAGING_DIR).join(id).join(name))
        }
        _ => Err(format!("{staged} is not a staged file")),
    }
}

/// Remove a staged file and its folder; nothing to do when it is gone.
pub fn discard(server_folder: &Path, staged: &str) {
    if let Some(dir) = staged_path(server_folder, staged)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The result text with the staged name, as Playwright links it, replaced
/// by the name the model asked for. On Windows the link has backslashes.
pub fn relink(text: &str, staged: &str, saved_as: &str) -> String {
    text.replace(staged, saved_as)
        .replace(&staged.replace('/', "\\"), saved_as)
}

/// One staged save; removes its folder when dropped, so an error or an
/// early return leaves nothing behind in the server's folder.
pub struct Staged {
    pub folder: PathBuf,
    pub staged: String,
    pub filename: String,
}

impl Drop for Staged {
    fn drop(&mut self) {
        discard(&self.folder, &self.staged);
    }
}

/// Where Playwright puts a file it names itself (a screenshot or PDF taken
/// without a name, the console log, a download), inside its own folder.
pub const SERVER_OUTPUT_DIR: &str = ".playwright-mcp";

/// Where those files are copied in the turn's folder, ignored by git.
pub const OUTPUT_DIR: &str = ".haruspex/playwright";

/// The files under [`SERVER_OUTPUT_DIR`] that `text` links, as Playwright
/// writes them (with `/`, or `\` on Windows), each with its path inside
/// that folder. A console link's `#L1-L4` is not part of the path.
fn output_links(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for sep in ['/', '\\'] {
        let prefix = format!("{SERVER_OUTPUT_DIR}{sep}");
        let mut rest = text;
        while let Some(at) = rest.find(&prefix) {
            let tail = &rest[at + prefix.len()..];
            let end = tail
                .find(|c: char| c.is_whitespace() || "()[]\"'`#<>".contains(c))
                .unwrap_or(tail.len());
            let inner = tail[..end].trim_end_matches(['.', ',', ':', ';']);
            let link = format!("{prefix}{inner}");
            let parts: Vec<&str> = inner.split(['/', '\\']).collect();
            let safe = !inner.is_empty()
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && *p != "." && *p != "..");
            if safe && !found.iter().any(|(l, _)| *l == link) {
                found.push((link, parts.join("/")));
            }
            rest = &tail[end..];
        }
    }
    found
}

/// Copy each file in the server's output folder that `text` links into
/// [`OUTPUT_DIR`] in `workdir`, so the file tools can read it, and point the
/// links there. A link that can't be copied is left as it was.
pub fn bring_outputs(text: &str, server_folder: &Path, workdir: &Path) -> String {
    let links = output_links(text);
    if links.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    let mut copied = false;
    for (link, inner) in links {
        let source = server_folder.join(SERVER_OUTPUT_DIR).join(&inner);
        // Only a plain file Playwright wrote: never a link out of its folder.
        if !std::fs::symlink_metadata(&source).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let dest_rel = format!("{OUTPUT_DIR}/{inner}");
        let Ok(dest) = crate::path_util::resolve_within(workdir, &dest_rel) else {
            continue;
        };
        let ok = dest
            .parent()
            .is_some_and(|p| std::fs::create_dir_all(p).is_ok())
            && std::fs::copy(&source, &dest).is_ok();
        if ok {
            out = out.replace(&link, &dest_rel);
            copied = true;
        }
    }
    if copied {
        // The folder ignores itself, as `.haruspex-request/` does: copies of
        // a browser's output never belong in the project's history.
        let _ = std::fs::write(workdir.join(OUTPUT_DIR).join(".gitignore"), "*\n");
    }
    out
}
