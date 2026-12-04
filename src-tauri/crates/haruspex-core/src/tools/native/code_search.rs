//! Read-only code search tools (`code_grep` and `code_glob`) using `grep`, `ignore`, and `globset`.

use std::path::PathBuf;

use async_trait::async_trait;
use globset::Glob;
use grep::regex::RegexMatcher;
use grep::searcher::sinks::UTF8;
use grep::searcher::Searcher;
use ignore::WalkBuilder;
use serde_json::{json, Value};

use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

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
        let root = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb
                } else if let Some(wd) = &ctx.workdir {
                    wd.join(pb)
                } else {
                    pb
                }
            }
            None => ctx.workdir.clone().unwrap_or_else(|| PathBuf::from(".")),
        };
        let max_matches = args
            .get("max_matches")
            .and_then(|v| v.as_u64())
            .unwrap_or(50) as usize;

        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let matcher = RegexMatcher::new(&pattern)
                .map_err(|e| format!("Invalid regex '{pattern}': {e}"))?;
            let mut searcher = Searcher::new();
            let mut hits = Vec::new();
            for entry in WalkBuilder::new(&root).build().flatten() {
                if hits.len() >= max_matches {
                    break;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&root)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .into_owned();
                let _ = searcher.search_path(
                    &matcher,
                    entry.path(),
                    UTF8(|line_num, line| {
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
        let root = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb
                } else if let Some(wd) = &ctx.workdir {
                    wd.join(pb)
                } else {
                    pb
                }
            }
            None => ctx.workdir.clone().unwrap_or_else(|| PathBuf::from(".")),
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
                    paths.push(rel.to_string_lossy().into_owned());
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
        let root = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb
                } else if let Some(wd) = &ctx.workdir {
                    wd.join(pb)
                } else {
                    pb
                }
            }
            None => ctx.workdir.clone().unwrap_or_else(|| PathBuf::from(".")),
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
                let Ok(text) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                let rel = entry
                    .path()
                    .strip_prefix(&root)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .into_owned();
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
