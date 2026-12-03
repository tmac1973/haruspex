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
