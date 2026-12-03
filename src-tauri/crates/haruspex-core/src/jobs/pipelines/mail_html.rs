//! Safe, styled Markdown → HTML & plain-text email renderer matching `src/lib/email/body.ts`.
//!
//! Renders headings, paragraphs, GFM pipe tables, unordered/ordered lists,
//! blockquotes, fenced code blocks, horizontal rules, bold, italic, inline code,
//! and safe links (`http://`, `https://`, `mailto:` only; no remote `<img>` tags).

use regex::Regex;
use std::sync::OnceLock;

const FOOTER: &str = "Sent by Haruspex research by email.";

fn esc_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn is_safe_href(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

fn render_inline(raw: &str) -> String {
    static CODE_RE: OnceLock<Regex> = OnceLock::new();
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    static BOLD_RE: OnceLock<Regex> = OnceLock::new();
    static ITALIC_RE: OnceLock<Regex> = OnceLock::new();
    static AUTOLINK_RE: OnceLock<Regex> = OnceLock::new();

    // Protect inline code spans with placeholders before escaping/formatting.
    let code_re = CODE_RE.get_or_init(|| Regex::new(r"`([^`\n]+)`").expect("valid regex"));
    let mut code_slots: Vec<String> = Vec::new();
    let with_code = code_re
        .replace_all(raw, |caps: &regex::Captures<'_>| {
            let idx = code_slots.len();
            code_slots.push(format!(
                "<code style=\"background:#f4f4f4;padding:1px 4px;border-radius:3px;font-size:0.92em\">{}</code>",
                esc_html(&caps[1])
            ));
            format!("\x00CODE{idx}\x00")
        })
        .into_owned();

    // Protect markdown links [label](url) before escaping/autolinking.
    let link_re =
        LINK_RE.get_or_init(|| Regex::new(r"\[([^\]\n]+)\]\(([^)\s]+)\)").expect("valid regex"));
    let mut link_slots: Vec<String> = Vec::new();
    let with_links = link_re
        .replace_all(&with_code, |caps: &regex::Captures<'_>| {
            let label = &caps[1];
            let url = &caps[2];
            let idx = link_slots.len();
            if is_safe_href(url) {
                link_slots.push(format!(
                    "<a href=\"{}\">{}</a>",
                    esc_html(url),
                    esc_html(label)
                ));
            } else {
                link_slots.push(esc_html(label));
            }
            format!("\x00LINK{idx}\x00")
        })
        .into_owned();

    let mut html = esc_html(&with_links);

    // Autolink bare http(s) URLs.
    let auto_re = AUTOLINK_RE.get_or_init(|| {
        Regex::new(r"https?://[^\s<>&\x00]+[^\s<>&\x00.,;:!?)}\]]").expect("regex")
    });
    html = auto_re
        .replace_all(&html, |caps: &regex::Captures<'_>| {
            let url = &caps[0];
            format!("<a href=\"{url}\">{url}</a>")
        })
        .into_owned();

    // Bold (**...**) then italic (*...*).
    let bold_re = BOLD_RE.get_or_init(|| Regex::new(r"\*\*([^*\n]+?)\*\*").expect("regex"));
    html = bold_re
        .replace_all(&html, "<strong>$1</strong>")
        .into_owned();

    let italic_re = ITALIC_RE.get_or_init(|| Regex::new(r"\*([^*\n]+?)\*").expect("regex"));
    html = italic_re.replace_all(&html, "<em>$1</em>").into_owned();

    for (idx, slot) in link_slots.iter().enumerate() {
        html = html.replace(&format!("\x00LINK{idx}\x00"), slot);
    }
    for (idx, slot) in code_slots.iter().enumerate() {
        html = html.replace(&format!("\x00CODE{idx}\x00"), slot);
    }
    html
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('|')
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && t.contains('-')
}

fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_ul_item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    t.strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("• "))
}

fn is_ol_item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let dot = t.find(". ")?;
    if dot > 0 && dot <= 4 && t[..dot].chars().all(|c| c.is_ascii_digit()) {
        Some(&t[dot + 2..])
    } else {
        None
    }
}

/// Convert Markdown to a styled, mail-client-safe HTML document matching Haruspex's email layout.
pub fn render_email_html(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut body = String::with_capacity(markdown.len() * 2);
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if trimmed.starts_with("```") {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            body.push_str(
                "<pre style=\"background:#f6f6f6;padding:8px;white-space:pre-wrap;border-radius:4px\"><code>",
            );
            body.push_str(&esc_html(&code_lines.join("\n")));
            body.push_str("</code></pre>");
            continue;
        }

        // Horizontal rule
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            body.push_str("<hr style=\"border:none;border-top:1px solid #ddd;margin:16px 0\">");
            i += 1;
            continue;
        }

        // Headings (# .. ####)
        if let Some(rest) = trimmed.strip_prefix("#### ") {
            body.push_str(&format!(
                "<h4 style=\"margin:14px 0 6px\">{}</h4>",
                render_inline(rest)
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            body.push_str(&format!(
                "<h3 style=\"margin:16px 0 6px\">{}</h3>",
                render_inline(rest)
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            body.push_str(&format!(
                "<h2 style=\"margin:18px 0 8px\">{}</h2>",
                render_inline(rest)
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            body.push_str(&format!(
                "<h1 style=\"margin:0 0 12px;font-size:22px\">{}</h1>",
                render_inline(rest)
            ));
            i += 1;
            continue;
        }

        // Pipe table
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let headers = split_table_cells(trimmed);
            i += 2;
            body.push_str("<table style=\"border-collapse:collapse;margin:12px 0\"><thead><tr>");
            for h in headers {
                body.push_str(&format!(
                    "<th style=\"border:1px solid #ccc;padding:4px 8px;text-align:left;background:#f4f4f4\">{}</th>",
                    render_inline(&h)
                ));
            }
            body.push_str("</tr></thead><tbody>");
            while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty() {
                let cells = split_table_cells(lines[i]);
                body.push_str("<tr>");
                for c in cells {
                    body.push_str(&format!(
                        "<td style=\"border:1px solid #ccc;padding:4px 8px;text-align:left\">{}</td>",
                        render_inline(&c)
                    ));
                }
                body.push_str("</tr>");
                i += 1;
            }
            body.push_str("</tbody></table>");
            continue;
        }

        // Blockquote
        if trimmed.starts_with('>') {
            let mut q_lines = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let q = lines[i].trim().trim_start_matches('>').trim_start();
                q_lines.push(render_inline(q));
                i += 1;
            }
            body.push_str(
                "<blockquote style=\"border-left:3px solid #ccc;margin:12px 0;padding:4px 12px;color:#444\">",
            );
            body.push_str(&q_lines.join("<br>"));
            body.push_str("</blockquote>");
            continue;
        }

        // Unordered list
        if is_ul_item(line).is_some() {
            body.push_str("<ul style=\"margin:8px 0;padding-left:22px\">");
            while i < lines.len() {
                if let Some(item) = is_ul_item(lines[i]) {
                    body.push_str(&format!(
                        "<li style=\"margin:4px 0\">{}</li>",
                        render_inline(item)
                    ));
                    i += 1;
                } else {
                    break;
                }
            }
            body.push_str("</ul>");
            continue;
        }

        // Ordered list
        if is_ol_item(line).is_some() {
            body.push_str("<ol style=\"margin:8px 0;padding-left:22px\">");
            while i < lines.len() {
                if let Some(item) = is_ol_item(lines[i]) {
                    body.push_str(&format!(
                        "<li style=\"margin:4px 0\">{}</li>",
                        render_inline(item)
                    ));
                    i += 1;
                } else {
                    break;
                }
            }
            body.push_str("</ol>");
            continue;
        }

        // Paragraph: collect contiguous normal lines
        let mut p_lines = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            let t = l.trim();
            if t.is_empty()
                || t.starts_with('#')
                || t.starts_with("```")
                || t.starts_with('>')
                || t == "---"
                || t == "***"
                || is_ul_item(l).is_some()
                || is_ol_item(l).is_some()
                || (t.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]))
            {
                break;
            }
            p_lines.push(render_inline(t));
            i += 1;
        }
        if !p_lines.is_empty() {
            body.push_str("<p style=\"margin:10px 0\">");
            body.push_str(&p_lines.join("<br>"));
            body.push_str("</p>");
        }
    }

    format!(
        "<!doctype html><html><body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;font-size:15px;line-height:1.5;color:#222;max-width:720px\">{body}<hr style=\"border:none;border-top:1px solid #ddd;margin:16px 0\"><p style=\"color:#777;font-size:12px\">{FOOTER}</p></body></html>"
    )
}

/// Convert Markdown to clean plain text with inline links written out as `label (url)`.
pub fn render_email_plain(markdown: &str) -> String {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    let link_re =
        LINK_RE.get_or_init(|| Regex::new(r"\[([^\]\n]+)\]\(([^)\s]+)\)").expect("valid regex"));
    let expanded = link_re.replace_all(markdown.trim(), |caps: &regex::Captures<'_>| {
        let label = &caps[1];
        let url = &caps[2];
        if label == url {
            url.to_string()
        } else {
            format!("{label} ({url})")
        }
    });
    format!("{expanded}\n\n—\n{FOOTER}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_tables_lists_bold_and_links() {
        let md = "# Title\n\nIntro with **bold** and *italic* and [NOAA](https://noaa.gov).\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n- item one\n- item two";
        let html = render_email_html(md);
        assert!(html.contains("<h1"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>italic</em>"));
        assert!(html.contains("<a href=\"https://noaa.gov\">NOAA</a>"));
        assert!(html.contains("<table"));
        assert!(html.contains("<th "));
        assert!(html.contains("<ul "));
        assert!(html.contains(FOOTER));
    }

    #[test]
    fn strips_unsafe_javascript_links() {
        let html = render_email_html("Click [here](javascript:alert(1))");
        assert!(!html.contains("javascript:"));
        assert!(html.contains("here"));
    }
}
