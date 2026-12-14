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
    /// `deep` is a deep-research turn's search: the host asks its provider
    /// for more results.
    async fn search(
        &self,
        query: &str,
        recency: Option<&str>,
        deep: bool,
    ) -> Result<Vec<WebSearchHit>, String>;

    async fn fetch_url(&self, url: &str) -> Result<WebFetchedPage, String>;

    /// The text of a document the app itself reads (a news feed), fetched
    /// through Settings → Network → Network Proxy rather than the search proxy.
    async fn fetch_document(&self, _url: &str) -> Result<String, String> {
        Err("Web fetch is not configured in this runtime".into())
    }

    /// The pictures a page carries (`og:image`, `<img>` and the like), each
    /// as `{ src, alt, width?, height? }` with `src` absolute.
    async fn page_images(&self, _url: &str) -> Result<Vec<Value>, String> {
        Err("Reading a page's images is not available in this runtime".into())
    }

    /// Free-to-use pictures for `query` from the image sources the host
    /// searches, each as `{ title, url, thumb_url, width, height, mime,
    /// license, attribution, description_url, source }`.
    async fn image_search(&self, _query: &str, _max_results: usize) -> Result<Vec<Value>, String> {
        Err("Image search is not available in this runtime".into())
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
        _deep: bool,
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
        match self.service.search(query, recency, ctx.deep_research).await {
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
            "Find free-to-use photos on Openverse, Wikimedia Commons and Wikipedia, with url, size, license and credit. Use it for a photo, or when the answer is about something visual: a place, an animal, an object, a person, a building. Not for a picture the user wants made, nor software screenshots or logos. Titles can be wrong.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "What to search for. Plain English works (\"Eiffel Tower at night\", \"red panda\", \"vintage motorcycle\")."
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "description": "How many results to return. Defaults to 5. Cap is 20."
                    }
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
        let Some(query) = non_blank_arg(&args, "query") else {
            return ToolOutput::err("Error: image_search needs a non-empty 'query'.");
        };
        let max_results = args
            .get("max_results")
            .and_then(Value::as_u64)
            .map_or(5, |n| n.clamp(1, 20) as usize);
        match self.service.image_search(query, max_results).await {
            Ok(results) if results.is_empty() => ToolOutput::ok(
                json!({
                    "results": [],
                    "note": format!("No images found for \"{query}\". Try a broader or different query.")
                })
                .to_string(),
            ),
            Ok(results) => {
                let mut content = json!({ "results": results }).to_string();
                content.push_str(&image_embed_hint(&results));
                ToolOutput {
                    fetched_image_urls: string_fields(&results, &["url", "thumb_url"]),
                    ..ToolOutput::ok(ctx.redactor.redact(&content))
                }
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&format!("Error: image_search: {e}"))),
        }
    }
}

/// The string argument `name`, when the model gave one that is not blank.
fn non_blank_arg<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Every non-empty string under any of `keys`, across `items`, in order.
fn string_fields(items: &[Value], keys: &[&str]) -> Vec<String> {
    items
        .iter()
        .flat_map(|item| keys.iter().filter_map(move |k| item.get(*k)))
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Ready-made markdown for the first three results. A model shown only URLs
/// rarely embeds one; shown the line to copy, it does.
fn image_embed_hint(results: &[Value]) -> String {
    let lines: Vec<String> = results
        .iter()
        .take(3)
        .filter_map(|r| {
            let thumb = r.get("thumb_url").and_then(Value::as_str)?;
            let title = r.get("title").and_then(Value::as_str).unwrap_or("");
            let title = title.strip_prefix("File:").unwrap_or(title);
            let title = match title.rsplit_once('.') {
                Some((stem, ext))
                    if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
                {
                    stem
                }
                _ => title,
            };
            Some(format!("![{title}]({thumb})"))
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n\n[Haruspex hint] To show an image, copy one of these lines into the answer you are \
         about to write, placing it just after the paragraph it illustrates:\n{}\n\
         Use at most 3, and only where a picture genuinely helps. An image you do not copy in \
         is never shown to the user.",
        lines.join("\n")
    )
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
            "Fetch a web page and return a list of image URLs found on it (img tags, og:image, etc.). Returns up to 50 results as { src, alt, width?, height? } objects. Use this to find images on a specific page, e.g. product photos from a manufacturer site.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The URL of the page to scan for images." }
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
        let Some(url) = non_blank_arg(&args, "url") else {
            return ToolOutput::err("Error: fetch_url_images needs a non-empty 'url'.");
        };
        let url = ensure_url_scheme(url);
        match self.service.page_images(&url).await {
            Ok(images) if images.is_empty() => ToolOutput::ok(
                json!({
                    "images": [],
                    "note": format!("No images found on {url}. The page may be client-rendered or blocked.")
                })
                .to_string(),
            ),
            Ok(images) => {
                // A `data:` picture is in the list for the model to see it
                // exists; only a fetchable address is one it may later embed.
                let fetched_image_urls = string_fields(&images, &["src"])
                    .into_iter()
                    .filter(|src| !src.starts_with("data:"))
                    .collect();
                let content = json!({ "images": images }).to_string();
                ToolOutput {
                    fetched_image_urls,
                    ..ToolOutput::ok(ctx.redactor.redact(&content))
                }
            }
            Err(e) => {
                ToolOutput::err(ctx.redactor.redact(&format!("Error: fetch_url_images: {e}")))
            }
        }
    }
}

/// `example.com/page` as the model often writes it, made fetchable.
fn ensure_url_scheme(url: &str) -> String {
    if url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use tokio_util::sync::CancellationToken;

    fn ctx() -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "web-test".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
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

    /// Serves fixed pictures, and records what it was asked.
    #[derive(Default)]
    struct Pictures {
        on_page: Vec<Value>,
        found: Vec<Value>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl WebResearchService for Pictures {
        async fn search(
            &self,
            query: &str,
            _: Option<&str>,
            deep: bool,
        ) -> Result<Vec<WebSearchHit>, String> {
            self.asked
                .lock()
                .unwrap()
                .push(format!("search {query} deep={deep}"));
            Ok(Vec::new())
        }

        async fn fetch_url(&self, _: &str) -> Result<WebFetchedPage, String> {
            Err("the page text is not what these tools use".into())
        }

        async fn page_images(&self, url: &str) -> Result<Vec<Value>, String> {
            self.asked.lock().unwrap().push(format!("page {url}"));
            Ok(self.on_page.clone())
        }

        async fn image_search(&self, query: &str, max: usize) -> Result<Vec<Value>, String> {
            self.asked
                .lock()
                .unwrap()
                .push(format!("search {query} x{max}"));
            Ok(self.found.clone())
        }
    }

    #[tokio::test]
    async fn fetch_url_images_lists_the_pages_pictures_as_the_scraper_found_them() {
        let service = Arc::new(Pictures {
            on_page: vec![
                json!({ "src": "https://example.com/hero.jpg", "alt": "Hero", "width": 1200, "height": null }),
                json!({ "src": "data:image/png;base64,AAAA", "alt": "", "width": null, "height": null }),
            ],
            ..Default::default()
        });
        let tool = FetchUrlImagesTool::new(service.clone());
        let out = tool
            .execute(json!({ "url": "example.com/shop" }), &ctx())
            .await;

        assert!(!out.is_error);
        // A bare host is fetched over https, as `fetch_url` does.
        assert_eq!(
            *service.asked.lock().unwrap(),
            ["page https://example.com/shop"]
        );
        let listed: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(listed["images"][0]["alt"], "Hero");
        assert_eq!(listed["images"].as_array().unwrap().len(), 2);
        // Only an address that can be fetched is one the answer may embed.
        assert_eq!(out.fetched_image_urls, ["https://example.com/hero.jpg"]);
    }

    #[tokio::test]
    async fn fetch_url_images_says_so_when_a_page_has_none() {
        let tool = FetchUrlImagesTool::new(Arc::new(Pictures::default()));
        let out = tool
            .execute(json!({ "url": "https://example.com" }), &ctx())
            .await;
        let listed: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(listed["images"], json!([]));
        assert!(listed["note"].as_str().unwrap().contains("No images found"));
    }

    #[tokio::test]
    async fn image_search_returns_the_results_and_lines_to_embed_them() {
        let service = Arc::new(Pictures {
            found: vec![json!({
                "title": "File:Red panda.jpg",
                "url": "https://img.example/red-panda.jpg",
                "thumb_url": "https://img.example/thumb/red-panda.jpg",
                "license": "CC BY-SA 4.0"
            })],
            ..Default::default()
        });
        let tool = ImageSearchTool::new(service.clone());
        let out = tool
            .execute(json!({ "query": "red panda", "max_results": 50 }), &ctx())
            .await;

        // The cap is the tool's, whatever the model asks for.
        assert_eq!(*service.asked.lock().unwrap(), ["search red panda x20"]);
        let (results, hint) = out.content.split_once("\n\n[Haruspex hint]").unwrap();
        let results: Value = serde_json::from_str(results).unwrap();
        assert_eq!(results["results"][0]["license"], "CC BY-SA 4.0");
        assert!(hint.contains("![Red panda](https://img.example/thumb/red-panda.jpg)"));
        assert_eq!(
            out.fetched_image_urls,
            [
                "https://img.example/red-panda.jpg",
                "https://img.example/thumb/red-panda.jpg"
            ]
        );
    }

    #[tokio::test]
    async fn a_blank_argument_is_refused_before_anything_is_fetched() {
        let service = Arc::new(Pictures::default());
        let search = ImageSearchTool::new(service.clone());
        let page = FetchUrlImagesTool::new(service.clone());
        assert!(
            search
                .execute(json!({ "query": "  " }), &ctx())
                .await
                .is_error
        );
        assert!(page.execute(json!({}), &ctx()).await.is_error);
        assert!(service.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_url_keeps_its_scheme_and_gains_one_only_when_it_has_none() {
        assert_eq!(ensure_url_scheme("example.com/a"), "https://example.com/a");
        assert_eq!(
            ensure_url_scheme("http://example.com"),
            "http://example.com"
        );
    }

    #[tokio::test]
    async fn a_deep_research_turn_tells_the_search_so() {
        let service = Arc::new(Pictures::default());
        let tool = WebSearchTool::new(service.clone());
        tool.execute(json!({ "query": "tide tables" }), &ctx())
            .await;
        let mut deep = ctx();
        deep.deep_research = true;
        tool.execute(json!({ "query": "tide tables" }), &deep).await;
        assert_eq!(
            *service.asked.lock().unwrap(),
            [
                "search tide tables deep=false",
                "search tide tables deep=true"
            ]
        );
    }
}
