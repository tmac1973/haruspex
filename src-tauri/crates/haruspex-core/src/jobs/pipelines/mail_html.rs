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

/// `[label](url)`, where the URL may hold balanced parentheses.
fn link_re() -> &'static Regex {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    LINK_RE.get_or_init(|| {
        Regex::new(r"\[([^\]\n]+)\]\(((?:[^()\s]|\([^()\s]*\))+)\)").expect("valid regex")
    })
}

/// A bare URL without what the sentence around it put at its end: punctuation,
/// emphasis marks, and a closing parenthesis the URL didn't open.
fn trim_bare_url(url: &str) -> &str {
    let mut end = url.len();
    let mut unopened = url
        .matches(')')
        .count()
        .saturating_sub(url.matches('(').count());
    for last in url.chars().rev() {
        match last {
            ')' if unopened > 0 => unopened -= 1,
            '.' | ',' | ';' | ':' | '!' | '?' | '}' | ']' | '*' | '_' | '~' | '\'' => {}
            _ => break,
        }
        end -= last.len_utf8();
    }
    &url[..end]
}

fn render_inline(raw: &str) -> String {
    static CODE_RE: OnceLock<Regex> = OnceLock::new();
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
    let mut link_slots: Vec<String> = Vec::new();
    let with_links = link_re()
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

    // Then bare http(s) URLs, before escaping turns their `&` into `&amp;`.
    let auto_re =
        AUTOLINK_RE.get_or_init(|| Regex::new(r#"https?://[^\s<>"\x00]+"#).expect("valid regex"));
    let with_links = auto_re
        .replace_all(&with_links, |caps: &regex::Captures<'_>| {
            let url = trim_bare_url(&caps[0]);
            if url.ends_with("//") {
                return caps[0].to_string();
            }
            let idx = link_slots.len();
            let href = esc_html(url);
            link_slots.push(format!("<a href=\"{href}\">{href}</a>"));
            format!("\x00LINK{idx}\x00{}", &caps[0][url.len()..])
        })
        .into_owned();

    let mut html = esc_html(&with_links);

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

/// A numbered item's number and text.
fn is_ol_item(line: &str) -> Option<(u32, &str)> {
    let t = line.trim_start();
    let dot = t.find(". ")?;
    if dot > 0 && dot <= 4 && t[..dot].chars().all(|c| c.is_ascii_digit()) {
        Some((t[..dot].parse().ok()?, &t[dot + 2..]))
    } else {
        None
    }
}

fn is_rule(trimmed: &str) -> bool {
    matches!(trimmed, "---" | "***" | "___")
}

/// A heading's level, 1 to 6, and its text.
fn heading(trimmed: &str) -> Option<(usize, &str)> {
    let text = trimmed.trim_start_matches('#');
    let level = trimmed.len() - text.len();
    let is_heading = (1..=6).contains(&level) && (text.is_empty() || text.starts_with([' ', '\t']));
    is_heading.then(|| (level, text.trim()))
}

fn starts_table(lines: &[&str], i: usize) -> bool {
    lines[i].contains('|') && lines.get(i + 1).is_some_and(|next| is_table_sep(next))
}

/// Whether line `i` starts a block of its own, so a paragraph ends before it.
fn starts_block(lines: &[&str], i: usize) -> bool {
    let t = lines[i].trim();
    heading(t).is_some()
        || t.starts_with("```")
        || t.starts_with('>')
        || is_rule(t)
        || is_ul_item(lines[i]).is_some()
        || is_ol_item(lines[i]).is_some()
        || starts_table(lines, i)
}

/// How far a line is indented, in columns; a tab counts as four.
fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Render the list whose first item is line `start`, with the lists and text
/// indented under its items. Blank lines between items don't end it. Returns
/// the HTML and the line after the list.
fn render_list(lines: &[&str], start: usize) -> (String, usize) {
    let base = indent_of(lines[start]);
    let first_number = is_ol_item(lines[start]).map(|(n, _)| n);
    let item_text = |line| match first_number {
        Some(_) => is_ol_item(line).map(|(_, text)| text),
        None => is_ul_item(line),
    };
    let mut items: Vec<String> = Vec::new();
    let mut i = start;
    while i < lines.len() {
        let mut at = i;
        while at < lines.len() && lines[at].trim().is_empty() {
            at += 1;
        }
        let Some(&line) = lines.get(at) else { break };
        let under_item = indent_of(line) >= base + 2;
        let is_item = is_ul_item(line).is_some() || is_ol_item(line).is_some();
        match items.last_mut() {
            Some(item) if under_item && is_item => {
                let (nested, next) = render_list(lines, at);
                item.push_str(&nested);
                i = next;
            }
            Some(item) if under_item && !starts_block(lines, at) => {
                item.push_str("<br>");
                item.push_str(&render_inline(line.trim()));
                i = at + 1;
            }
            _ => {
                let Some(text) = item_text(line).filter(|_| indent_of(line) >= base) else {
                    break;
                };
                items.push(render_inline(text));
                i = at + 1;
            }
        }
    }
    let (tag, number) = match first_number {
        // The list may go on from one that a block between them ended.
        Some(n) if n != 1 => ("ol", format!(" start=\"{n}\"")),
        Some(_) => ("ol", String::new()),
        None => ("ul", String::new()),
    };
    let items: String = items
        .iter()
        .map(|item| format!("<li style=\"margin:4px 0\">{item}</li>"))
        .collect();
    let html = format!("<{tag}{number} style=\"margin:8px 0;padding-left:22px\">{items}</{tag}>");
    (html, i)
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
        if is_rule(trimmed) {
            body.push_str("<hr style=\"border:none;border-top:1px solid #ddd;margin:16px 0\">");
            i += 1;
            continue;
        }

        // Headings (# .. ######)
        if let Some((level, text)) = heading(trimmed) {
            let (tag, style) = match level {
                1 => ("h1", "margin:0 0 12px;font-size:22px"),
                2 => ("h2", "margin:18px 0 8px"),
                3 => ("h3", "margin:16px 0 6px"),
                _ => ("h4", "margin:14px 0 6px"),
            };
            body.push_str(&format!(
                "<{tag} style=\"{style}\">{}</{tag}>",
                render_inline(text)
            ));
            i += 1;
            continue;
        }

        // Pipe table
        if starts_table(&lines, i) {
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

        // List
        if is_ul_item(line).is_some() || is_ol_item(line).is_some() {
            let (list, next) = render_list(&lines, i);
            body.push_str(&list);
            i = next;
            continue;
        }

        // Paragraph: this line, whatever it is, and the normal lines after it.
        let mut p_lines = vec![render_inline(trimmed)];
        i += 1;
        while i < lines.len() && !lines[i].trim().is_empty() && !starts_block(&lines, i) {
            p_lines.push(render_inline(lines[i].trim()));
            i += 1;
        }
        body.push_str("<p style=\"margin:10px 0\">");
        body.push_str(&p_lines.join("<br>"));
        body.push_str("</p>");
    }

    format!(
        "<!doctype html><html><body style=\"font-family:-apple-system,Segoe UI,Roboto,sans-serif;font-size:15px;line-height:1.5;color:#222;max-width:720px\">{body}<hr style=\"border:none;border-top:1px solid #ddd;margin:16px 0\"><p style=\"color:#777;font-size:12px\">{FOOTER}</p></body></html>"
    )
}

/// Convert Markdown to clean plain text with inline links written out as `label (url)`.
pub fn render_email_plain(markdown: &str) -> String {
    let expanded = link_re().replace_all(markdown.trim(), |caps: &regex::Captures<'_>| {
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

    /// The HTML of `md` without the document around it.
    fn body_of(md: &str) -> String {
        let html = render_email_html(md);
        let start = html.find("max-width:720px\">").unwrap() + "max-width:720px\">".len();
        let end = html.rfind("<hr style").unwrap();
        html[start..end].to_string()
    }

    #[test]
    fn deep_headings_render_and_a_hash_without_a_space_is_text() {
        assert!(body_of("##### Notes").contains(">Notes</h4>"));
        assert!(body_of("###### Notes").contains(">Notes</h4>"));
        assert_eq!(
            body_of("#1 pick: blue\n#2 pick: red"),
            "<p style=\"margin:10px 0\">#1 pick: blue<br>#2 pick: red</p>"
        );
        assert!(body_of("####### seven").contains("<p style=\"margin:10px 0\">####### seven</p>"));
    }

    /// Every way to join these lines renders to the end, with its words kept.
    #[test]
    fn awkward_lines_never_stall_the_renderer() {
        let lines = [
            "",
            " ",
            "#",
            "##",
            "# ",
            "#x",
            "##### x",
            "####### x",
            "#\tx",
            "```",
            "``` x",
            ">",
            "> x",
            "---",
            "***",
            "___",
            "- ",
            "-",
            "* x",
            "  - x",
            "\t- x",
            "1. x",
            "1.",
            "9999. x",
            "12345. x",
            "   1. x",
            "|",
            "| x |",
            "|---|",
            "x | x",
            "    x",
            "\u{a0}x",
            "• x",
            "é. x",
        ];
        for a in lines {
            for b in lines {
                for c in lines {
                    let html = body_of(&[a, b, c].join("\n"));
                    let words = |s: &str| s.matches('x').count();
                    // A fence's own line and its language aren't shown.
                    if ![a, b, c].iter().any(|l| l.starts_with("```")) {
                        assert!(
                            words(&html) >= words(a) + words(b) + words(c),
                            "{a:?} {b:?} {c:?}: {html}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn links_keep_their_whole_address() {
        let bare = body_of("[1] Guide — https://a.example/w?v=1&t=2");
        assert!(
            bare.contains(
                "<a href=\"https://a.example/w?v=1&amp;t=2\">https://a.example/w?v=1&amp;t=2</a>"
            ),
            "{bare}"
        );
        let planet = "https://en.wikipedia.org/wiki/Mercury_(planet)";
        let href = format!("href=\"{planet}\"");
        for md in [
            format!("[Mercury]({planet})"),
            format!("[1] Mercury — {planet}"),
            format!("(see {planet})"),
            format!("**{planet}**"),
            format!("\"{planet}\"."),
            format!("<{planet}>"),
        ] {
            assert!(body_of(&md).contains(&href), "{md}: {}", body_of(&md));
        }
        assert!(body_of("Read https://a.example/x, then rest.")
            .contains("https://a.example/x</a>, then rest."));
        assert!(!body_of("Type https:// first").contains("<a "));
    }

    #[test]
    fn a_url_cannot_break_out_of_its_link() {
        let html = body_of("https://a.example/\"onclick=x [b](https://b.example/\"y<z)");
        assert!(
            !html.contains("\"onclick") && !html.contains("<z"),
            "{html}"
        );
    }

    #[test]
    fn plain_text_writes_a_link_with_parentheses_out_whole() {
        let url = "https://en.wikipedia.org/wiki/Mercury_(planet)";
        let text = render_email_plain(&format!("[Mercury]({url}) is hot"));
        assert!(text.starts_with(&format!("Mercury ({url}) is hot")));
    }

    #[test]
    fn a_numbered_list_keeps_its_numbers() {
        for md in [
            "1. one\n2. two\n3. three",
            "1. one\n\n2. two\n\n3. three",
            "1. one\n   - detail\n2. two\n   more on two\n\n   - detail\n3. three",
        ] {
            let html = body_of(md);
            assert_eq!(html.matches("<ol").count(), 1, "{html}");
            assert!(html.contains("three</li></ol>"), "{html}");
        }
        let nested = body_of("1. one\n   - detail\n2. two");
        assert!(
            nested.contains(">one<ul") && nested.contains(">detail</li></ul></li>"),
            "{nested}"
        );
        // A block between two items ends the list; the next one counts on.
        let split = body_of("1. one\n```\ncode\n```\n2. two");
        assert!(split.contains("<ol start=\"2\""), "{split}");
    }
}
