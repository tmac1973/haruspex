//! Compile-time bundled Haruspex user guide pages (`docs/guide/*.md`).
//!
//! Populated by `build.rs` so `haruspex_docs` works identically in desktop,
//! headless daemon, and tests without any Tauri asset-resolver dependency.

include!(concat!(env!("OUT_DIR"), "/guide_pages.rs"));

/// Return the list of available guide page slugs, sorted alphabetically.
pub fn list_pages() -> Vec<&'static str> {
    GUIDE_PAGES.iter().map(|(slug, _)| *slug).collect()
}

/// Look up a guide page by slug (with or without `.md` suffix, case-insensitive).
pub fn get_page(slug: &str) -> Option<&'static str> {
    let norm = slug.trim().trim_end_matches(".md").to_ascii_lowercase();
    GUIDE_PAGES
        .iter()
        .find(|(s, _)| s.eq_ignore_ascii_case(&norm))
        .map(|(_, content)| *content)
}

/// Simple keyword search across bundled guide pages, returning `(slug, title, snippet)`.
pub fn search_pages(query: &str, max_results: usize) -> Vec<(&'static str, String, String)> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(usize, &'static str, String, String)> = Vec::new();
    for (slug, body) in GUIDE_PAGES {
        let lower_slug = slug.to_ascii_lowercase();
        let lower_body = body.to_ascii_lowercase();
        let mut score = 0usize;
        for term in &terms {
            if lower_slug.contains(term) {
                score += 5;
            }
            score += lower_body.matches(term.as_str()).count();
        }
        if score == 0 {
            continue;
        }
        let title = body
            .lines()
            .find(|l| l.starts_with("# "))
            .map(|l| l.trim_start_matches("# ").trim().to_string())
            .unwrap_or_else(|| (*slug).to_string());
        let snippet = body
            .lines()
            .find(|l| {
                let ll = l.to_ascii_lowercase();
                terms.iter().any(|t| ll.contains(t))
            })
            .unwrap_or("")
            .trim()
            .chars()
            .take(200)
            .collect::<String>();
        scored.push((score, *slug, title, snippet));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    scored
        .into_iter()
        .take(max_results)
        .map(|(_, slug, title, snippet)| (slug, title, snippet))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundles_guide_pages_from_docs_dir() {
        let pages = list_pages();
        assert!(
            pages.len() >= 10,
            "expected bundled guide pages, got {}",
            pages.len()
        );
        assert!(get_page("getting-started").is_some());
        assert!(get_page("getting-started.md").is_some());
        assert!(get_page("nonexistent-page-xyz").is_none());
    }

    #[test]
    fn searches_bundled_guide_pages() {
        let hits = search_pages("settings", 5);
        assert!(!hits.is_empty());
    }
}
