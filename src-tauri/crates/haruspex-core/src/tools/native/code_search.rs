//! Read-only code search tools (`code_grep` and `code_glob`) using `grep`, `ignore`, and `globset`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use globset::Glob;
use grep::regex::RegexMatcher;
use grep::searcher::sinks::Lossy;
use grep::searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use serde_json::{json, Value};

use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

/// The folder a search starts from: its `path` inside the working directory,
/// checked as the file tools check one (a WSL session's through its share),
/// or the working directory itself.
fn search_root(args: &Value, ctx: &ToolExecContext) -> Result<PathBuf, String> {
    let workdir = ctx.workdir.as_deref();
    match (args.get("path").and_then(|v| v.as_str()), workdir) {
        (Some(p), Some(_)) => super::fs::resolve_path(p, workdir),
        (None, Some(_)) => super::fs::resolve_path(".", workdir),
        (Some(p), None) => Ok(PathBuf::from(p)),
        (None, None) => Ok(PathBuf::from(".")),
    }
}

/// `path` relative to the search's `root`, or its name when the search is of
/// that one file; with `/` on a WSL share, where the model works in Linux paths.
fn shown_rel(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let rel = match path.file_name() {
        Some(name) if rel.as_os_str().is_empty() => Path::new(name),
        _ => rel,
    }
    .to_string_lossy();
    if crate::wsl_path::parse_wsl_unc(&root.to_string_lossy()).is_some() {
        rel.replace('\\', "/")
    } else {
        rel.into_owned()
    }
}

pub struct CodeGrepTool;

#[async_trait]
impl NativeTool for CodeGrepTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "code_grep",
            "Search files under a directory using a regular expression (respecting .gitignore).",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression to search for" },
                    "path": { "type": "string", "description": "Optional directory or file path" },
                    "max_matches": { "type": "integer", "description": "Maximum number of matching lines (default 50)" }
                },
                "required": ["pattern"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "code_grep".into(),
            family: "code".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let pattern = match args.get("pattern").and_then(|v| v.as_str()) {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'pattern'"),
        };
        let root = match search_root(&args, ctx) {
            Ok(root) => root,
            Err(e) => return ToolOutput::err(e),
        };
        let max_matches = args
            .get("max_matches")
            .and_then(|v| v.as_u64())
            .unwrap_or(50) as usize;

        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let matcher = RegexMatcher::new(&pattern)
                .map_err(|e| format!("Invalid regex '{pattern}': {e}"))?;
            // Text that isn't UTF-8 is searched too; a file with a NUL is no text.
            let mut searcher = SearcherBuilder::new()
                .binary_detection(BinaryDetection::quit(0))
                .build();
            let mut hits = Vec::new();
            for entry in WalkBuilder::new(&root).build().flatten() {
                if hits.len() >= max_matches {
                    break;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let rel = shown_rel(entry.path(), &root);
                let _ = searcher.search_path(
                    &matcher,
                    entry.path(),
                    Lossy(|line_num, line| {
                        if hits.len() < max_matches {
                            hits.push(format!("{rel}:{line_num}:{}", line.trim_end()));
                        }
                        Ok(hits.len() < max_matches)
                    }),
                );
            }
            if hits.is_empty() {
                Ok("No matches found.".into())
            } else {
                Ok(hits.join("\n"))
            }
        })
        .await;

        match res {
            Ok(Ok(s)) => ToolOutput::ok(s),
            Ok(Err(e)) => ToolOutput::err(format!("Error: {e}")),
            Err(e) => ToolOutput::err(format!("Error: grep task failed: {e}")),
        }
    }
}

pub struct CodeGlobTool;

#[async_trait]
impl NativeTool for CodeGlobTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "code_glob",
            "Find files matching a glob pattern (respecting .gitignore).",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern (e.g. '**/*.rs')" },
                    "path": { "type": "string", "description": "Optional root directory" },
                    "max_results": { "type": "integer", "description": "Maximum paths to return (default 100)" }
                },
                "required": ["pattern"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "code_glob".into(),
            family: "code".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let pattern = match args.get("pattern").and_then(|v| v.as_str()) {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'pattern'"),
        };
        let root = match search_root(&args, ctx) {
            Ok(root) => root,
            Err(e) => return ToolOutput::err(e),
        };
        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(100) as usize;

        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let matcher = Glob::new(&pattern)
                .map_err(|e| format!("Invalid glob '{pattern}': {e}"))?
                .compile_matcher();
            let mut paths = Vec::new();
            for entry in WalkBuilder::new(&root).build().flatten() {
                if paths.len() >= max_results {
                    break;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                if matcher.is_match(rel) || matcher.is_match(entry.path()) {
                    paths.push(shown_rel(entry.path(), &root));
                }
            }
            paths.sort();
            if paths.is_empty() {
                Ok("No matching files found.".into())
            } else {
                Ok(paths.join("\n"))
            }
        })
        .await;

        match res {
            Ok(Ok(s)) => ToolOutput::ok(s),
            Ok(Err(e)) => ToolOutput::err(format!("Error: {e}")),
            Err(e) => ToolOutput::err(format!("Error: glob task failed: {e}")),
        }
    }
}

/// Ranked multi-token code search tool (`search_code`) over workspace source files.
pub struct SearchCodeTool;

#[async_trait]
impl NativeTool for SearchCodeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "search_code",
            "Search the workspace codebase by natural-language or identifier query and return the top-ranked matching files and line snippets.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Identifiers, symbols, or keywords to search for" },
                    "path": { "type": "string", "description": "Optional subdirectory to restrict the search" },
                    "limit": { "type": "integer", "description": "Maximum ranked files to return (default 10)" }
                },
                "required": ["query"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "search_code".into(),
            family: "code".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let query = match args.get("query").and_then(|v| v.as_str()) {
            Some(q) if !q.trim().is_empty() => q.trim().to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'query'"),
        };
        let root = match search_root(&args, ctx) {
            Ok(root) => root,
            Err(e) => return ToolOutput::err(e),
        };
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(10)
            .clamp(1, 30) as usize;
        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| s.len() >= 2)
            .collect();
        if tokens.is_empty() {
            return ToolOutput::err("Error: query must contain at least one 2+ char term");
        }

        let res = tokio::task::spawn_blocking(move || -> String {
            let mut scored: Vec<(usize, String, Vec<String>)> = Vec::new();
            for entry in WalkBuilder::new(&root).build().flatten() {
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if meta.len() > 512 * 1024 {
                    continue;
                }
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    continue;
                };
                if bytes.contains(&0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                let rel = shown_rel(entry.path(), &root);
                let rel_lower = rel.to_ascii_lowercase();
                let mut score: usize = 0;
                for tok in &tokens {
                    if rel_lower.contains(tok.as_str()) {
                        score += 5;
                    }
                }
                let mut snippets = Vec::new();
                for (idx, line) in text.lines().enumerate() {
                    let lower = line.to_ascii_lowercase();
                    let line_hits = tokens.iter().filter(|t| lower.contains(t.as_str())).count();
                    if line_hits > 0 {
                        score += line_hits * 2;
                        if snippets.len() < 4 {
                            snippets.push(format!("  L{}: {}", idx + 1, line.trim()));
                        }
                    }
                }
                if score > 0 {
                    scored.push((score, rel, snippets));
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            scored.truncate(limit);
            if scored.is_empty() {
                return "No matching code found.".into();
            }
            scored
                .into_iter()
                .map(|(s, rel, snips)| {
                    if snips.is_empty() {
                        format!("{rel} (score {s})")
                    } else {
                        format!("{rel} (score {s}):\n{}", snips.join("\n"))
                    }
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .await;

        match res {
            Ok(s) => ToolOutput::ok(s),
            Err(e) => ToolOutput::err(format!("Error: search_code failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::native::fs::tests::ctx_for;

    #[tokio::test]
    async fn a_search_stays_inside_the_working_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::write(proj.join("src").join("lib.rs"), "fn needle() {}\n").unwrap();
        std::fs::write(tmp.path().join("secret.txt"), "needle\n").unwrap();
        let ctx = ctx_for(&proj);

        let found = CodeGrepTool
            .execute(json!({ "pattern": "needle" }), &ctx)
            .await;
        assert!(!found.is_error, "{}", found.content);
        assert!(found.content.contains("lib.rs:1:fn needle() {}"));

        for outside in [tmp.path().to_string_lossy().into_owned(), "..".into()] {
            for out in [
                CodeGrepTool
                    .execute(json!({ "pattern": "needle", "path": outside }), &ctx)
                    .await,
                CodeGlobTool
                    .execute(json!({ "pattern": "*.txt", "path": outside }), &ctx)
                    .await,
                SearchCodeTool
                    .execute(json!({ "query": "needle", "path": outside }), &ctx)
                    .await,
            ] {
                assert!(out.is_error, "{outside}: {}", out.content);
                assert!(out.content.contains("outside"), "{}", out.content);
            }
        }
    }

    #[tokio::test]
    async fn a_file_that_is_not_utf8_is_searched_and_one_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        // Latin-1: \xE9 is é.
        std::fs::write(
            dir.path().join("legacy.c"),
            b"/* total caf\xE9 */\nint total;\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("app.bin"), b"\0\xFFtotal\n").unwrap();
        let ctx = ctx_for(dir.path());
        for path in [".", "legacy.c"] {
            let out = CodeGrepTool
                .execute(json!({ "pattern": "total", "path": path }), &ctx)
                .await;
            assert_eq!(
                out.content,
                "legacy.c:1:/* total caf\u{FFFD} */\nlegacy.c:2:int total;"
            );
            let ranked = SearchCodeTool
                .execute(json!({ "query": "total", "path": path }), &ctx)
                .await;
            assert!(ranked.content.starts_with("legacy.c (score"));
            assert!(!ranked.content.contains("app.bin"), "{}", ranked.content);
        }
    }

    #[test]
    fn a_wsl_search_shows_linux_paths() {
        let root = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        let file = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj\src\lib.rs");
        let shown = shown_rel(file, root);
        if cfg!(windows) {
            assert_eq!(shown, "src/lib.rs");
        } else {
            // Off Windows `\` is no separator, so nothing strips; the WSL
            // case never arises there. What it shows still uses `/`.
            assert!(!shown.contains('\\'), "{shown}");
        }
    }
}
