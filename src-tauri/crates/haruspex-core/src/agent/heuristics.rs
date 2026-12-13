//! Pure heuristics for code-context detection, image-only queries, remote markdown
//! image detection (respecting fetched hero images), clarifying questions, and nudge prompts.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::agent::parser::strip_think_blocks;
use crate::agent::types::ChatMessage;

const CODE_FILE_EXTS: &[&str] = &[
    ".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".svelte", ".vue", ".rs", ".go", ".c",
    ".h", ".cpp", ".hpp", ".cc", ".java", ".kt", ".cs", ".rb", ".php", ".sh", ".bash", ".zsh",
    ".ps1", ".sql", ".css", ".scss", ".html", ".zig", ".lua", ".swift", ".r", ".jl",
];

fn is_code_file_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    CODE_FILE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

pub fn is_code_context(messages: &[ChatMessage]) -> bool {
    static DIAG_RE: OnceLock<Regex> = OnceLock::new();
    let diag_re = DIAG_RE.get_or_init(|| Regex::new(r#"(?i)<diagnostics file="([^"]+)""#).unwrap());

    for msg in messages.iter().rev() {
        if msg.role == "tool" {
            let text = msg.text();
            if let Some(cap) = diag_re.captures(&text) {
                if is_code_file_path(&cap[1]) {
                    return true;
                }
            }
            continue;
        }
        if msg.role == "assistant" {
            if let Some(calls) = &msg.tool_calls {
                if !calls.is_empty() {
                    for tc in calls {
                        if tc.function.name == "run_python" {
                            return true;
                        }
                        if tc.function.name == "fs_edit_text" || tc.function.name == "fs_write_text"
                        {
                            if let Ok(v) = serde_json::from_str::<Value>(&tc.function.arguments) {
                                if let Some(p) = v.get("path").and_then(|p| p.as_str()) {
                                    if is_code_file_path(p) {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                    return false;
                }
            }
        }
        // A message of tool pictures belongs to the round, not to the user.
        if msg.role == "user" && !crate::agent::tool_images::is_tool_images_message(msg) {
            return false;
        }
    }
    false
}

pub fn looks_like_image_only_request(content: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)\b(show|find|get|give|send)\s+(me\s+)?(a\s+|some\s+|the\s+)?(pic(ture)?s?|photos?|images?|shots?)\b|\bwhat\s+do(es)?\s+.*look\s+like\b|\bpic(ture)?s?\s+of\b|\bimages?\s+of\b").unwrap()
    });
    re.is_match(content)
}

/// True if `content` contains remote `http(s)` markdown image links not in `allowed_urls`
/// (and not local `haruspex-img.localhost` cache URLs).
pub fn wrote_remote_image_markdown(content: &str, allowed_urls: &HashSet<String>) -> bool {
    static IMG_RE: OnceLock<Regex> = OnceLock::new();
    let re = IMG_RE.get_or_init(|| Regex::new(r"(?i)!\[[^\]]*\]\(\s*(https?:[^)\s]*)").unwrap());
    let visible = strip_think_blocks(content);
    for cap in re.captures_iter(&visible) {
        let url = &cap[1];
        if is_own_media_url(url) || allowed_urls.contains(url) {
            continue;
        }
        return true;
    }
    false
}

/// A link to the app's own media cache in its Windows (and Android) form,
/// `http://haruspex-img.localhost/…`, and the same for `haruspex-audio` and
/// `haruspex-video` (`cache_url` in services). Elsewhere these are
/// `haruspex-img://localhost/…`, which is not http and never looks remote.
fn is_own_media_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("HTTP://"))
        .unwrap_or("");
    let host = rest.split('/').next().unwrap_or("").to_ascii_lowercase();
    host.strip_prefix("haruspex-")
        .and_then(|h| h.strip_suffix(".localhost"))
        .is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()))
}

/// Extract `[Image: https://...]` hero-image URLs surfaced by `fetch_url` / `research_url`.
pub fn extract_fetched_image_urls(tool_output: &str) -> Vec<String> {
    static HERO_RE: OnceLock<Regex> = OnceLock::new();
    let re = HERO_RE.get_or_init(|| Regex::new(r"\[Image:\s*(https?://[^\]\s]+)\]").unwrap());
    re.captures_iter(tool_output)
        .map(|c| c[1].to_string())
        .collect()
}

pub fn looks_like_clarifying_question(content: &str) -> bool {
    let trimmed = content.trim();
    !trimmed.is_empty() && trimmed.ends_with('?')
}

pub fn has_non_thinking_content(content: Option<&str>) -> bool {
    let Some(c) = content else {
        return false;
    };
    !strip_think_blocks(c).trim().is_empty()
}

pub fn phantom_image_nudge_prompt() -> &'static str {
    "STOP. Your answer contains image links, but you never called image_search, so those URLs are ones you made up. They do not exist and nothing will be displayed. You MUST call image_search now to find real pictures. Your NEXT output must be a tool_calls block invoking image_search — do not reply with text. When the results come back, use a thumb_url exactly as it appears in them, and never write an image URL from memory."
}

pub fn research_nudge_prompt() -> &'static str {
    "STOP. The only tool you have called this turn is image_search, which finds pictures and tells you nothing about the subject. You MUST now call web_search for the topic, then fetch_url or research_url on 2-3 of the results. Do NOT reply with text describing what you plan to search for — your NEXT output must be a tool_calls block."
}

pub fn diversity_nudge_prompt(fetched_count: usize) -> String {
    let how_many = if fetched_count == 0 {
        "no pages"
    } else {
        "only one page"
    };
    format!(
        "STOP. You have opened {how_many} this turn. A complete answer needs 2–3 distinct sources. You MUST now call fetch_url on two or three additional URLs from the prior web_search results. Do NOT reply with text — your NEXT output must be a tool_calls block."
    )
}

pub fn file_write_nudge_prompt() -> &'static str {
    "STOP. The user asked for a file to be created on disk, but you have not called any fs_write_* tool yet. Call the appropriate fs_write_* tool now with the complete content — do not reply with prose."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetched_hero_image_whitelists_markdown_image() {
        let mut allowed = HashSet::new();
        allowed.insert("https://example.com/hero.jpg".into());
        assert!(!wrote_remote_image_markdown(
            "Here it is: ![Hero](https://example.com/hero.jpg)",
            &allowed
        ));
        assert!(wrote_remote_image_markdown(
            "Fake: ![Fake](https://upload.wikimedia.org/made_up.jpg)",
            &allowed
        ));
    }

    #[test]
    fn the_apps_own_media_links_on_windows_are_not_made_up() {
        let none = HashSet::new();
        let hash = "a".repeat(64);
        for scheme in ["haruspex-img", "haruspex-video", "haruspex-audio"] {
            let text = format!("Here it is: ![rain](http://{scheme}.localhost/{hash})");
            assert!(!wrote_remote_image_markdown(&text, &none), "{scheme}");
        }
        // A look-alike on the network is still one the model made up.
        for url in [
            "https://haruspex-video.localhost.example.com/x.png",
            "http://evil.example/haruspex-img.localhost/x.png",
            "https://haruspex-img.example.com/x.png",
        ] {
            assert!(
                wrote_remote_image_markdown(&format!("![x]({url})"), &none),
                "{url}"
            );
        }
    }

    #[test]
    fn extracts_hero_image_markers() {
        let urls = extract_fetched_image_urls(
            "Article text\n[Image: https://cdn.example.com/a.png]\nMore",
        );
        assert_eq!(urls, vec!["https://cdn.example.com/a.png"]);
    }
}
