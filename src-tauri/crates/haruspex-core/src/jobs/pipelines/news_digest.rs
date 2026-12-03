//! `news_digest` unattended pipeline: backs Home's News card.
//!
//! 1. Fetch: downloads configured RSS/Atom feeds with `reqwest`, parses items with `quick-xml`,
//!    keeps entries from the last `hours` (newest first, capped at 60).
//! 2. Pick: runs a single tool-less JSON turn to select stories matching the user's interests,
//!    dropping any hallucinated IDs so headlines, links, and sources come verbatim from the feeds.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{json, Value};

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::{extract_picked_items, PipelineContext};

const MAX_CANDIDATES: usize = 60;
const SUMMARY_CHARS: usize = 200;
const DEFAULT_HOURS: i64 = 24;
const DEFAULT_MAX: usize = 6;

const SYSTEM_PROMPT: &str = "You pick news stories that match a person's interests. You answer with JSON only, and you only use ids from the list you are given.";

#[derive(Clone, Debug)]
struct FeedItem {
    id: String,
    title: String,
    link: String,
    source: String,
    published: Option<i64>,
    summary: String,
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_feed_date_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp_millis());
    }
    None
}

fn parse_rss_or_atom(xml: &str, fallback_source: &str) -> Vec<FeedItem> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut feed_title = String::new();
    let mut in_item = false;
    let mut cur_tag = String::new();
    let mut title = String::new();
    let mut link = String::new();
    let mut guid = String::new();
    let mut summary = String::new();
    let mut pub_date = String::new();
    let mut items = Vec::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.local_name().as_ref().to_ascii_lowercase();
                if name == "item" || name == "entry" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    guid.clear();
                    summary.clear();
                    pub_date.clear();
                } else if in_item && name == "link" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "href" && link.is_empty() {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                link = v.into_owned();
                            }
                        }
                    }
                    cur_tag = name;
                } else {
                    cur_tag = name;
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name().as_ref().to_ascii_lowercase();
                if in_item && name == "link" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "href" && link.is_empty() {
                            if let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default()) {
                                link = v.into_owned();
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(e)) => {
                let text = e.xml_content(quick_xml::XmlVersion::default());
                if !in_item {
                    if cur_tag == "title" && feed_title.is_empty() {
                        feed_title = text.trim().to_string();
                    }
                } else {
                    match cur_tag.as_str() {
                        "title" => title.push_str(&text),
                        "link" if link.is_empty() => link.push_str(&text),
                        "guid" | "id" => guid.push_str(&text),
                        "description" | "summary" | "content" if summary.is_empty() => {
                            summary.push_str(&text)
                        }
                        "pubdate" | "published" | "updated" if pub_date.is_empty() => {
                            pub_date.push_str(&text)
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::CData(e)) => {
                let text: &str = e.as_ref();
                if !in_item {
                    if cur_tag == "title" && feed_title.is_empty() {
                        feed_title = text.trim().to_string();
                    }
                } else {
                    match cur_tag.as_str() {
                        "title" => title.push_str(text),
                        "description" | "summary" | "content" if summary.is_empty() => {
                            summary.push_str(text)
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name().as_ref().to_ascii_lowercase();
                if name == "item" || name == "entry" {
                    in_item = false;
                    let clean_title = strip_html_tags(&title);
                    let clean_link = link.trim().to_string();
                    let id = if !guid.trim().is_empty() {
                        guid.trim().to_string()
                    } else if !clean_link.is_empty() {
                        clean_link.clone()
                    } else {
                        clean_title.clone()
                    };
                    if !clean_title.is_empty() && !id.is_empty() {
                        let source = if feed_title.is_empty() {
                            fallback_source.to_string()
                        } else {
                            feed_title.clone()
                        };
                        items.push(FeedItem {
                            id,
                            title: clean_title,
                            link: clean_link,
                            source,
                            published: parse_feed_date_ms(&pub_date),
                            summary: strip_html_tags(&summary),
                        });
                    }
                }
                cur_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    items
}

async fn fetch_feed(client: &reqwest::Client, url: &str) -> Result<Vec<FeedItem>, String> {
    let resp = client
        .get(url)
        .header(
            "Accept",
            "application/rss+xml, application/atom+xml, application/xml, text/xml",
        )
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("failed to read feed body: {e}"))?;
    Ok(parse_rss_or_atom(&body, url))
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Reading news feeds");
    let cfg = ctx.type_config();
    let feeds: Vec<String> = cfg
        .get("feeds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
                .collect()
        })
        .unwrap_or_default();
    let interests = cfg
        .get("interests")
        .and_then(|v| v.as_str())
        .unwrap_or("Technology, science, and major world news");
    let hours = cfg
        .get("hours")
        .and_then(|v| v.as_i64())
        .map(|n| n.clamp(1, 24 * 30))
        .unwrap_or(DEFAULT_HOURS);
    let max = cfg
        .get("max")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 50) as usize)
        .unwrap_or(DEFAULT_MAX);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Haruspex/0.2 RSS Reader")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let mut all_items = Vec::new();
    let mut notes = Vec::new();
    for url in &feeds {
        match fetch_feed(&client, url).await {
            Ok(list) => {
                let name = list
                    .first()
                    .map(|i| i.source.as_str())
                    .unwrap_or(url.as_str());
                notes.push(format!("- {name}: {} items", list.len()));
                all_items.extend(list);
            }
            Err(e) => {
                notes.push(format!("- Skipped {url}: {e}"));
            }
        }
    }

    let cutoff_ms = chrono::Utc::now().timestamp_millis() - hours * 3_600_000;
    let mut dedup = HashSet::new();
    let mut fresh: Vec<FeedItem> = all_items
        .into_iter()
        .filter(|i| i.published.map(|p| p >= cutoff_ms).unwrap_or(true))
        .filter(|i| dedup.insert(i.id.clone()))
        .collect();
    fresh.sort_by_key(|a| std::cmp::Reverse(a.published.unwrap_or(0)));
    fresh.truncate(MAX_CANDIDATES);

    if fresh.is_empty() {
        return Ok(JobRunOutput {
            kind: "news_digest".into(),
            title: ctx.job.name.clone(),
            summary: "No recent items to pick from.".into(),
            markdown: notes.join("\n"),
            items: Vec::new(),
            notebook_id: None,
        });
    }

    ctx.emit_progress(format!("Selecting top stories from {} items", fresh.len()));
    let mut lines = Vec::with_capacity(fresh.len());
    for (i, item) in fresh.iter().enumerate() {
        let excerpt: String = item.summary.chars().take(SUMMARY_CHARS).collect();
        lines.push(format!(
            "{}. id: {}\n   {} ({})\n   {}",
            i + 1,
            item.id,
            item.title,
            item.source,
            excerpt
        ));
    }
    let prompt = format!(
        "Here are {} news items.\n\n{}\n\nWhich of them match these interests: {}\n\nReply with only a JSON object: {{\"items\":[{{\"id\":\"…\",\"summary\":\"…\"}}]}}. Use the ids exactly as written above. Pick at most {}, best match first, and none if nothing fits. \"summary\" says in under 20 words what the story is.",
        fresh.len(),
        lines.join("\n"),
        interests,
        max
    );

    let reply = ctx.run_toolless_turn("pick", SYSTEM_PROMPT, prompt).await?;
    let by_id: HashMap<&str, &FeedItem> = fresh.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut seen = HashSet::new();
    let mut items: Vec<Value> = Vec::new();
    let mut md_lines = Vec::new();

    for picked in extract_picked_items(&reply) {
        if items.len() >= max {
            break;
        }
        let Some(id) = picked.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(item) = by_id.get(id) else {
            continue;
        };
        let summary = picked
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        md_lines.push(format!("- {} — {}", item.title, summary));
        items.push(json!({
            "id": item.id,
            "summary": summary,
            "source": {
                "title": item.title,
                "link": item.link,
                "source": item.source,
                "published": item.published,
                "excerpt": item.summary,
            }
        }));
    }

    let summary = if items.is_empty() {
        "Nothing matches your interests.".into()
    } else {
        format!("{} news item(s)", items.len())
    };
    Ok(JobRunOutput {
        kind: "news_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: md_lines.join("\n"),
        items,
        notebook_id: None,
    })
}
