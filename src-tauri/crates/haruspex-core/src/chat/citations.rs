//! Markdown citation extraction and deduplication.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

/// Extract unique `http(s)` citation URLs from markdown link syntax `[label](url)`.
pub fn extract_citation_urls(markdown: &str) -> Vec<String> {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    let re = LINK_RE.get_or_init(|| Regex::new(r"\[[^\]]+\]\((https?://[^)\s]+)\)").unwrap());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in re.captures_iter(markdown) {
        let url = cap[1].trim_end_matches(['.', ',', ';']).to_string();
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_unique_markdown_citations() {
        let md = "See [Rust](https://rust-lang.org) and [Docs](https://docs.rs) and [Again](https://rust-lang.org).";
        assert_eq!(
            extract_citation_urls(md),
            vec!["https://rust-lang.org", "https://docs.rs"]
        );
    }
}
