//! `haruspex_docs` native tool backed by compile-time bundled `docs/guide/*.md`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::guide;
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

pub struct HaruspexDocsTool;

#[async_trait]
impl NativeTool for HaruspexDocsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "haruspex_docs",
            "Read or search Haruspex's built-in user guide pages.",
            json!({
                "type": "object",
                "properties": {
                    "page": { "type": "string", "description": "Guide page slug to read (e.g. 'getting-started')" },
                    "query": { "type": "string", "description": "Keyword query to search guide pages" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "haruspex_docs".into(),
            family: "docs".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        if let Some(page) = args.get("page").and_then(|v| v.as_str()) {
            return match guide::get_page(page) {
                Some(content) => ToolOutput::ok(content),
                None => ToolOutput::err(format!(
                    "Error: Unknown guide page '{page}'. Available pages: {}",
                    guide::list_pages().join(", ")
                )),
            };
        }
        if let Some(query) = args.get("query").and_then(|v| v.as_str()) {
            let hits = guide::search_pages(query, 8);
            if hits.is_empty() {
                return ToolOutput::ok(format!("No guide pages matched '{query}'."));
            }
            let lines: Vec<String> = hits
                .into_iter()
                .map(|(slug, title, snippet)| format!("- **{slug}** ({title}): {snippet}"))
                .collect();
            return ToolOutput::ok(lines.join("\n"));
        }
        ToolOutput::ok(format!(
            "Available guide pages: {}",
            guide::list_pages().join(", ")
        ))
    }
}
