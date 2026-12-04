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

    /// The text of a document the app itself reads (a news feed), fetched
    /// through Settings → Network → Network Proxy rather than the search proxy.
    async fn fetch_document(&self, _url: &str) -> Result<String, String> {
        Err("Web fetch is not configured in this runtime".into())
    }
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

/// Deep URL reader (`research_url`) with larger extraction budget and optional topic focus.
pub struct ResearchUrlTool {
    service: Arc<dyn WebResearchService>,
}

impl ResearchUrlTool {
    pub fn new(service: Arc<dyn WebResearchService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for ResearchUrlTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "research_url",
            "Read a long article, documentation page, or specification URL in depth and extract passages relevant to a question.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP/HTTPS URL to read in depth" },
                    "question": { "type": "string", "description": "Optional focus question or topic to extract" }
                },
                "required": ["url"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "research_url".into(),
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
        let question = args.get("question").and_then(|v| v.as_str()).unwrap_or("");
        match self.service.fetch_url(url).await {
            Ok(page) => {
                let header = match &page.title {
                    Some(t) if !t.trim().is_empty() => {
                        format!("# {}\nURL: {}\n\n", t.trim(), page.url)
                    }
                    _ => format!("URL: {}\n\n", page.url),
                };
                let body = if !question.trim().is_empty() && page.text.len() > 24_000 {
                    let terms: Vec<String> = question
                        .split_whitespace()
                        .map(|w| w.to_ascii_lowercase())
                        .filter(|w| w.len() >= 3)
                        .collect();
                    let mut paras: Vec<(usize, &str)> = page
                        .text
                        .split("\n\n")
                        .map(|p| {
                            let low = p.to_ascii_lowercase();
                            let score = terms.iter().filter(|t| low.contains(t.as_str())).count();
                            (score, p)
                        })
                        .collect();
                    paras.sort_by_key(|a| std::cmp::Reverse(a.0));
                    let selected: Vec<&str> = paras.into_iter().take(25).map(|(_, p)| p).collect();
                    format!("{header}{}", selected.join("\n\n"))
                } else {
                    format!("{header}{}", page.text)
                };
                let redacted = ctx.redactor.redact(&body);
                ToolOutput::ok(truncate_with_note(&redacted, 28_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

/// Web image search tool (`image_search`).
pub struct ImageSearchTool {
    service: Arc<dyn WebResearchService>,
}

impl ImageSearchTool {
    pub fn new(service: Arc<dyn WebResearchService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for ImageSearchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "image_search",
            "Search the web for relevant reference images or photographs.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Image search query" }
                },
                "required": ["query"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "image_search".into(),
            family: "web".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(query) = args.get("query").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: query");
        };
        let q = format!("{query} images photo");
        match self.service.search(&q, None).await {
            Ok(hits) => {
                if hits.is_empty() {
                    return ToolOutput::ok(format!("No image results found for: {query}"));
                }
                let mut out = String::new();
                let mut urls = Vec::new();
                for (i, h) in hits.iter().take(8).enumerate() {
                    urls.push(h.url.clone());
                    out.push_str(&format!(
                        "{}. {} — {}\n   {}\n",
                        i + 1,
                        h.title.trim(),
                        h.url.trim(),
                        h.snippet.trim()
                    ));
                }
                ToolOutput {
                    content: ctx.redactor.redact(&out),
                    is_error: false,
                    images: Vec::new(),
                    fetched_image_urls: urls,
                    is_blocked_web_read: false,
                }
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

/// Extract image URLs referenced on a web page (`fetch_url_images`).
pub struct FetchUrlImagesTool {
    service: Arc<dyn WebResearchService>,
}

impl FetchUrlImagesTool {
    pub fn new(service: Arc<dyn WebResearchService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for FetchUrlImagesTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "fetch_url_images",
            "Fetch a web page and extract image URLs embedded in it.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Web page URL to scan for images" }
                },
                "required": ["url"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "fetch_url_images".into(),
            family: "web".into(),
            deferred_on_lean: true,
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
                let mut img_urls = Vec::new();
                for tok in page.text.split_whitespace() {
                    let clean = tok.trim_matches(|c: char| {
                        matches!(c, '(' | ')' | '[' | ']' | '"' | '\'' | '<' | '>' | ',')
                    });
                    if (clean.starts_with("https://") || clean.starts_with("http://"))
                        && [".png", ".jpg", ".jpeg", ".webp", ".gif", ".svg"]
                            .iter()
                            .any(|ext| clean.to_ascii_lowercase().contains(ext))
                        && !img_urls.iter().any(|u| u == clean)
                    {
                        img_urls.push(clean.to_string());
                    }
                }
                let content = if img_urls.is_empty() {
                    format!("No direct image URLs extracted from {}", page.url)
                } else {
                    format!(
                        "Extracted {} image URL(s) from {}:\n{}",
                        img_urls.len(),
                        page.url,
                        img_urls.join("\n")
                    )
                };
                ToolOutput {
                    content: ctx.redactor.redact(&content),
                    is_error: false,
                    images: Vec::new(),
                    fetched_image_urls: img_urls,
                    is_blocked_web_read: false,
                }
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}
