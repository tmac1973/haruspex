//! Reply image URL extraction and allowlist resolution.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

/// Extract all `http(s)` markdown image URLs `![alt](url)` from a reply.
pub fn extract_markdown_image_urls(markdown: &str) -> Vec<String> {
    static IMG_RE: OnceLock<Regex> = OnceLock::new();
    let re = IMG_RE.get_or_init(|| Regex::new(r"(?i)!\[[^\]]*\]\(\s*(https?://[^)\s]+)").unwrap());
    re.captures_iter(markdown)
        .map(|c| c[1].to_string())
        .collect()
}

/// Filter reply image URLs to those eligible for display (present in `allowed_urls`
/// or served by local `haruspex-img.localhost` cache).
pub fn resolve_reply_images(markdown: &str, allowed_urls: &HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for url in extract_markdown_image_urls(markdown) {
        if (url.contains("haruspex-img.localhost/") || allowed_urls.contains(&url))
            && seen.insert(url.clone())
        {
            out.push(url);
        }
    }
    out
}
