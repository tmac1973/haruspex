//! Pluggable web research service (`web_search` and `fetch_url`) for `haruspex-core`.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::text_util::truncate_with_note;
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

/// A single web search result returned by [`WebResearchService::search`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebSearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Extracted text content of a fetched web page.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebFetchedPage {
    pub url: String,
    pub title: Option<String>,
    pub text: String,
}

/// Host-supplied web search and page-fetch implementation (backed by
/// `src-tauri/src/proxy/` on Desktop).
#[async_trait]
pub trait WebResearchService: Send + Sync {
    async fn search(&self, query: &str, recency: Option<&str>)
        -> Result<Vec<WebSearchHit>, String>;

    async fn fetch_url(&self, url: &str) -> Result<WebFetchedPage, String>;
}

/// Default no-op implementation used in offline unit tests.
pub struct NoopWebResearchService;

#[async_trait]
impl WebResearchService for NoopWebResearchService {
    async fn search(
        &self,
        _query: &str,
        _recency: Option<&str>,
    ) -> Result<Vec<WebSearchHit>, String> {
        Err("Web search is not configured in this runtime".into())
    }

    async fn fetch_url(&self, _url: &str) -> Result<WebFetchedPage, String> {
        Err("Web fetch is not configured in this runtime".into())
    }
}

pub struct WebSearchTool {
    service: Arc<dyn WebResearchService>,
}

impl WebSearchTool {
    pub fn new(service: Arc<dyn WebResearchService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for WebSearchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "web_search",
            "Search the web for up-to-date, verified information and sources. Use this to research factual questions instead of relying on training memory.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query" },
                    "recency": {
                        "type": "string",
                        "enum": ["any", "day", "week", "month", "year"],
                        "description": "Optional recency filter"
                    }
                },
                "required": ["query"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "web_search".into(),
            family: "web".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(query) = args.get("query").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: query");
        };
        let recency = args.get("recency").and_then(|v| v.as_str());
        match self.service.search(query, recency).await {
            Ok(hits) => {
                if hits.is_empty() {
                    return ToolOutput::ok(format!("No web search results found for: {query}"));
                }
                let mut out = String::new();
                for (idx, h) in hits.iter().take(10).enumerate() {
                    out.push_str(&format!(
                        "{}. **{}**\n   URL: {}\n   {}\n\n",
                        idx + 1,
                        h.title.trim(),
                        h.url.trim(),
                        h.snippet.trim()
                    ));
                }
                let redacted = ctx.redactor.redact(&out);
                ToolOutput::ok(truncate_with_note(&redacted, 16_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

pub struct FetchUrlTool {
    service: Arc<dyn WebResearchService>,
}

impl FetchUrlTool {
    pub fn new(service: Arc<dyn WebResearchService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for FetchUrlTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fetch_url",
            "Fetch and extract the main readable text content of a web page URL.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP/HTTPS URL to fetch" }
                },
                "required": ["url"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fetch_url".into(),
            family: "web".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(url) = args.get("url").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: url");
        };
        match self.service.fetch_url(url).await {
            Ok(page) => {
                let header = match &page.title {
                    Some(t) if !t.trim().is_empty() => {
                        format!("# {}\nURL: {}\n\n", t.trim(), page.url)
                    }
                    _ => format!("URL: {}\n\n", page.url),
                };
                let body = format!("{header}{}", page.text);
                let redacted = ctx.redactor.redact(&body);
                ToolOutput::ok(truncate_with_note(&redacted, 20_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}
