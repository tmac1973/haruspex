//! `news_digest`: the job behind Home's News card. Two stages.
//!
//! - Fetch (no model): read each feed and keep the items from the last
//!   `hours`, newest first.
//! - Pick: one model turn chooses the items that match the user's interests,
//!   by id, each with a one-line summary. Ids it made up are dropped, and the
//!   card's headline, link and source come from the feed, never from the model.
//!
//! The Rust side of `src/lib/agent/jobs/types/news-digest/` (`pipeline.ts`
//! and `feeds.ts`).

use std::collections::{HashMap, HashSet};

use quick_xml::escape::{resolve_html5_entity, unescape_with};
use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::jobs::pipelines::card_result::{
    parse_digest_config, pick_with_retry, FieldType, ResultSchema,
};
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome};
use crate::time_util::now_ms;

/// Items the model chooses from, newest first.
const MAX_CANDIDATES: usize = 60;
/// Summary characters the model sees per item.
const PROMPT_SUMMARY_CHARS: usize = 200;
/// Summary characters kept from a feed's description.
const FEED_SUMMARY_CHARS: usize = 300;
const DEFAULT_HOURS: u32 = 24;
const DEFAULT_MAX: usize = 6;

const FETCH: i64 = 0;
const PICK: i64 = 1;

const NOT_A_FEED: &str = "Not a feed.";

const SYSTEM_PROMPT: &str = "You pick news stories that match a person’s interests. You answer with JSON only, and you only use ids from the list you are given.";

#[derive(Clone, Debug, PartialEq)]
struct FeedItem {
    /// Stable across fetches: from the feed URL and the item's guid (or
    /// link), so the card can tell which headlines are new.
    id: String,
    title: String,
    link: String,
    /// The feed's own title ("BBC News").
    source: String,
    /// Epoch ms, or `None` when the item has no date.
    published: Option<i64>,
    /// The first 300 characters of the description, without markup.
    summary: String,
}

/// The first 16 hex characters of SHA-256 over the text.
fn short_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Text without HTML tags, entities or runs of white space.
fn plain_text(html: &str) -> String {
    let mut stripped = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                // A tag is a word break: "<p>a</p><p>b</p>" reads "a b".
                stripped.push(' ');
            }
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    let decoded = match unescape_with(&stripped, resolve_html5_entity) {
        Ok(text) => text.into_owned(),
        // A stray "&" is not an entity: keep the text as it is.
        Err(_) => stripped,
    };
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_feed_date(raw: &str) -> Option<i64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(at) = chrono::DateTime::parse_from_rfc2822(text) {
        return Some(at.timestamp_millis());
    }
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(at.timestamp_millis());
    }
    // A date with no zone is local time, and a bare day is midnight UTC, as
    // `Date.parse` reads them.
    if let Ok(at) = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S") {
        return at
            .and_local_timezone(chrono::Local)
            .single()
            .map(|t| t.timestamp_millis());
    }
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc().timestamp_millis())
}

/// One `<item>` or `<entry>` while it is being read: its direct children.
#[derive(Default)]
struct RawItem {
    /// The text of the first child of each name.
    children: HashMap<String, String>,
    /// Atom `<link>` children, as (rel, href).
    links: Vec<(String, String)>,
}

impl RawItem {
    /// The text of the first of `names` that has any.
    fn child_text(&self, names: &[&str]) -> String {
        names
            .iter()
            .filter_map(|name| self.children.get(*name))
            .map(|text| text.trim())
            .find(|text| !text.is_empty())
            .unwrap_or_default()
            .to_string()
    }

    /// An Atom entry's link: its `rel="alternate"` one (a link with no `rel`
    /// is one), else its first.
    fn atom_link(&self) -> String {
        self.links
            .iter()
            .find(|(rel, _)| rel.is_empty() || rel == "alternate")
            .or_else(|| self.links.first())
            .map(|(_, href)| href.trim().to_string())
            .unwrap_or_default()
    }
}

fn link_attrs(start: &quick_xml::events::BytesStart<'_>) -> (String, String) {
    let mut rel = String::new();
    let mut href = String::new();
    for attr in start.attributes().flatten() {
        let value = attr
            .normalized_value(XmlVersion::default())
            .map(|v| v.into_owned())
            .unwrap_or_default();
        match attr.key.local_name().as_ref() {
            "rel" => rel = value,
            "href" => href = value,
            _ => {}
        }
    }
    (rel, href)
}

/// The items of an RSS 2.0, RSS 1.0 or Atom document. `Err("Not a feed.")`
/// for anything else, such as an HTML page where a feed was expected.
fn parse_feed(xml: &str, feed_url: &str) -> Result<Vec<FeedItem>, String> {
    let mut reader = Reader::from_str(xml);

    let mut stack: Vec<String> = Vec::new();
    let mut saw_root = false;
    let mut is_atom = false;
    let mut feed_title = String::new();
    // Text of the element being captured, and the stack depth it opened at.
    let mut capture: Option<(usize, String)> = None;
    let mut item: Option<(usize, RawItem)> = None;
    let mut raw_items: Vec<RawItem> = Vec::new();

    loop {
        let event = reader.read_event().map_err(|_| NOT_A_FEED.to_string())?;
        match event {
            Event::Start(start) => {
                let name = start.local_name().as_ref().to_string();
                if stack.is_empty() {
                    if !is_feed_root(&name) {
                        return Err(NOT_A_FEED.into());
                    }
                    is_atom = name == "feed";
                    saw_root = true;
                }
                stack.push(name.clone());
                let depth = stack.len();
                match &mut item {
                    Some((item_depth, raw)) if depth == *item_depth + 1 => {
                        if name == "link" {
                            raw.links.push(link_attrs(&start));
                        }
                        capture = Some((depth, String::new()));
                    }
                    Some(_) => {}
                    None if name == "item" || name == "entry" => {
                        item = Some((depth, RawItem::default()));
                    }
                    // The feed's own title: the channel's, or the Atom root's.
                    None if name == "title" && feed_title.is_empty() && is_feed_title(&stack) => {
                        capture = Some((depth, String::new()));
                    }
                    None => {}
                }
            }
            Event::Empty(start) => {
                let name = start.local_name().as_ref().to_string();
                if stack.is_empty() {
                    // An empty root: a feed with nothing in it.
                    if !is_feed_root(&name) {
                        return Err(NOT_A_FEED.into());
                    }
                    saw_root = true;
                } else if let Some((item_depth, raw)) = &mut item {
                    if stack.len() == *item_depth && name == "link" {
                        raw.links.push(link_attrs(&start));
                    }
                }
            }
            Event::Text(text) => {
                if let Some((_, buf)) = &mut capture {
                    buf.push_str(&text.xml_content(XmlVersion::default()));
                }
            }
            Event::CData(data) => {
                if let Some((_, buf)) = &mut capture {
                    buf.push_str(&data.xml_content(XmlVersion::default()));
                }
            }
            Event::GeneralRef(reference) => {
                if let Some((_, buf)) = &mut capture {
                    if let Ok(Some(ch)) = reference.resolve_char_ref() {
                        buf.push(ch);
                    } else {
                        let name = reference.xml_content(XmlVersion::default());
                        match resolve_html5_entity(&name) {
                            Some(text) => buf.push_str(text),
                            // An entity nobody defined: leave it as written.
                            None => {
                                buf.push('&');
                                buf.push_str(&name);
                                buf.push(';');
                            }
                        }
                    }
                }
            }
            Event::End(_) => {
                let depth = stack.len();
                let name = stack.pop().unwrap_or_default();
                if capture.as_ref().is_some_and(|(at, _)| *at == depth) {
                    let (_, text) = capture.take().unwrap_or_default();
                    match &mut item {
                        Some((_, raw)) => {
                            raw.children.entry(name).or_insert(text);
                        }
                        None => feed_title = text.trim().to_string(),
                    }
                } else if item.as_ref().is_some_and(|(at, _)| *at == depth) {
                    if let Some((_, raw)) = item.take() {
                        raw_items.push(raw);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_root || !stack.is_empty() {
        return Err(NOT_A_FEED.into());
    }

    let source = if feed_title.is_empty() {
        url::Url::parse(feed_url)
            .ok()
            .and_then(|u| u.host_str().map(String::from))
            .unwrap_or_else(|| feed_url.to_string())
    } else {
        feed_title
    };

    let mut items = Vec::with_capacity(raw_items.len());
    for raw in raw_items {
        let link = if is_atom {
            raw.atom_link()
        } else {
            raw.child_text(&["link"])
        };
        let guid = raw.child_text(&[if is_atom { "id" } else { "guid" }]);
        let key = if guid.is_empty() { link.clone() } else { guid };
        let title = plain_text(&raw.child_text(&["title"]));
        if key.is_empty() || title.is_empty() {
            continue;
        }
        let date = if is_atom {
            raw.child_text(&["published", "updated"])
        } else {
            raw.child_text(&["pubDate", "date"])
        };
        let description = if is_atom {
            raw.child_text(&["summary", "content"])
        } else {
            raw.child_text(&["description", "encoded"])
        };
        items.push(FeedItem {
            id: short_hash(&format!("{feed_url}\n{key}")),
            title,
            link,
            source: source.clone(),
            published: parse_feed_date(&date),
            summary: plain_text(&description)
                .chars()
                .take(FEED_SUMMARY_CHARS)
                .collect(),
        });
    }
    Ok(items)
}

/// Whether `name` is the root element of an Atom, RSS 2.0 or RSS 1.0 document.
fn is_feed_root(name: &str) -> bool {
    matches!(name, "feed" | "rss" | "RDF")
}

/// Whether the `<title>` on top of `stack` is the feed's own: a child of
/// `<channel>`, or of the root when there is no channel (Atom).
fn is_feed_title(stack: &[String]) -> bool {
    match stack {
        [_, title] => title == "title",
        [_, channel, title] => channel == "channel" && title == "title",
        _ => false,
    }
}

/// The items a pick chooses from: from the last `hours` (undated ones kept),
/// one per link, newest first, at most `cap`.
fn fresh_items(mut items: Vec<FeedItem>, hours: u32, now: i64, cap: usize) -> Vec<FeedItem> {
    let floor = now - i64::from(hours) * 3_600_000;
    items.retain(|i| i.published.is_none_or(|at| at >= floor));
    items.sort_by_key(|i| std::cmp::Reverse(i.published.unwrap_or(0)));
    let mut seen = HashSet::new();
    items.retain(|i| {
        let key = if i.link.is_empty() { &i.id } else { &i.link };
        seen.insert(key.clone())
    });
    items.truncate(cap);
    items
}

fn pick_prompt(items: &[FeedItem], interests: &str, max: usize) -> String {
    let lines: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let summary: String = c.summary.chars().take(PROMPT_SUMMARY_CHARS).collect();
            format!(
                "{}. id: {}\n   {} ({})\n   {summary}",
                i + 1,
                c.id,
                c.title,
                c.source
            )
        })
        .collect();
    format!(
        "Here are {} news items.\n\n{}\n\nWhich of them match these interests: {interests}\n\nReply with only a JSON object: {{\"items\":[{{\"id\":\"…\",\"summary\":\"…\"}}]}}. Use the ids exactly as written above. Pick at most {max}, best match first, and none if nothing fits. \"summary\" says in under 20 words what the story is.",
        items.len(),
        lines.join("\n")
    )
}

/// The Fetch stage: every feed's fresh items, and a line per feed.
async fn fetch_items(
    ctx: &PipelineContext,
    feeds: &[String],
    hours: u32,
) -> Result<(Vec<FeedItem>, Vec<String>), String> {
    let mut all = Vec::new();
    let mut notes = Vec::new();
    for url in feeds {
        ctx.check_cancelled()?;
        let fetched = match ctx.core.web_research.fetch_document(url).await {
            Ok(xml) => parse_feed(&xml, url),
            Err(e) => Err(e),
        };
        match fetched {
            Ok(items) => {
                let name = items.first().map_or(url.as_str(), |i| i.source.as_str());
                notes.push(format!("- {name}: {} items", items.len()));
                all.extend(items);
            }
            // One feed down doesn't stop the others.
            Err(e) => notes.push(format!("- Skipped {url}: {e}")),
        }
    }
    Ok((fresh_items(all, hours, now_ms(), MAX_CANDIDATES), notes))
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let config = parse_digest_config(
        &ctx.type_config(),
        DEFAULT_HOURS,
        DEFAULT_MAX,
        "feeds",
        "interests",
    );

    ctx.emit_progress("Reading news feeds");
    ctx.start_step(FETCH, "Fetch");
    let (items, notes) = fetch_items(ctx, &config.list, config.hours).await?;
    let fetched = if notes.is_empty() {
        "No feeds to read.".to_string()
    } else {
        notes.join("\n")
    };
    ctx.finish_step(FETCH, &fetched, None);

    ctx.start_step(PICK, "Pick");
    if items.is_empty() {
        ctx.finish_step(PICK, "No recent items to pick from.", None);
        return Ok(PipelineOutcome::with_result(json!({ "items": [] })));
    }

    ctx.emit_progress(format!("Picking from {} news items", items.len()));
    let known: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    let schema = ResultSchema {
        id_field: "id",
        fields: &[("summary", FieldType::String)],
        max: config.max,
    };
    let picked = pick_with_retry(
        ctx,
        "pick",
        SYSTEM_PROMPT,
        &pick_prompt(&items, &config.text, config.max),
        &schema,
        &known,
    )
    .await?;

    let mut result: Vec<Value> = Vec::with_capacity(picked.items.len());
    let mut lines: Vec<String> = Vec::with_capacity(picked.items.len() + 1);
    for chosen in &picked.items {
        let id = chosen.get("id").and_then(Value::as_str).unwrap_or_default();
        // `keep_known_ids` left only ids that are candidates.
        let Some(item) = items.iter().find(|i| i.id == id) else {
            continue;
        };
        let summary = chosen
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_default();
        lines.push(format!("- {} — {summary}", item.title));
        result.push(json!({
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
    if picked.dropped > 0 {
        lines.push(format!(
            "- Ignored {} id(s) the model made up.",
            picked.dropped
        ));
    }
    let output = if lines.is_empty() {
        "Nothing matches your interests.".to_string()
    } else {
        lines.join("\n")
    };
    ctx.finish_step(PICK, &output, Some(&picked.stats));
    Ok(PipelineOutcome::with_result(json!({ "items": result })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/">
  <channel>
    <title>Example &amp; Co</title>
    <link>https://example.com/</link>
    <item>
      <title>Cats &amp; dogs</title>
      <link>https://example.com/a</link>
      <guid>tag:example.com,2026:a</guid>
      <pubDate>Tue, 01 Dec 2026 10:00:00 GMT</pubDate>
      <description>&lt;p&gt;Fish &amp;amp; chips&lt;/p&gt;&lt;p&gt;More&lt;/p&gt;</description>
    </item>
    <item>
      <title><![CDATA[Second <b>story</b>]]></title>
      <link>https://example.com/b</link>
      <description><![CDATA[<p>In CDATA</p>]]></description>
    </item>
    <item><link>https://example.com/untitled</link></item>
  </channel>
</rss>"#;

    const ATOM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Feed</title>
  <entry>
    <title>Entry one</title>
    <link rel="self" href="https://example.org/self"/>
    <link rel="alternate" href="https://example.org/one"/>
    <id>urn:uuid:1</id>
    <updated>2026-12-01T12:00:00Z</updated>
    <summary>Summary text</summary>
  </entry>
</feed>"#;

    #[test]
    fn reads_rss_items_with_entities_cdata_and_escaped_markup() {
        let items = parse_feed(RSS, "https://example.com/rss").unwrap();
        assert_eq!(items.len(), 2, "an item with no title is left out");
        assert_eq!(items[0].title, "Cats & dogs");
        assert_eq!(items[0].source, "Example & Co");
        assert_eq!(items[0].link, "https://example.com/a");
        assert_eq!(items[0].summary, "Fish & chips More");
        assert_eq!(
            items[0].published,
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
                    .unwrap()
                    .timestamp_millis()
            )
        );
        assert_eq!(items[1].title, "Second story");
        assert_eq!(items[1].summary, "In CDATA");
        assert_eq!(items[1].published, None);
    }

    #[test]
    fn an_items_id_comes_from_the_feed_url_and_its_guid_or_link() {
        let items = parse_feed(RSS, "https://example.com/rss").unwrap();
        assert_eq!(
            items[0].id,
            short_hash("https://example.com/rss\ntag:example.com,2026:a")
        );
        assert_eq!(
            items[1].id,
            short_hash("https://example.com/rss\nhttps://example.com/b")
        );
        assert_eq!(items[0].id.len(), 16);
        // The same item under another feed URL is another id.
        let other = parse_feed(RSS, "https://mirror.example/rss").unwrap();
        assert_ne!(items[0].id, other[0].id);
    }

    #[test]
    fn reads_atom_entries_and_prefers_the_alternate_link() {
        let items = parse_feed(ATOM, "https://example.org/atom").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "Atom Feed");
        assert_eq!(items[0].link, "https://example.org/one");
        assert_eq!(
            items[0].id,
            short_hash("https://example.org/atom\nurn:uuid:1")
        );
        assert_eq!(items[0].summary, "Summary text");
        assert!(items[0].published.is_some());
    }

    #[test]
    fn a_feed_with_no_title_is_named_by_its_host() {
        let xml = "<rss><channel><item><title>T</title><link>https://h.example/x</link></item></channel></rss>";
        let items = parse_feed(xml, "https://h.example/feed.xml").unwrap();
        assert_eq!(items[0].source, "h.example");
    }

    #[test]
    fn refuses_what_is_not_a_feed() {
        let html = "<html><head><title>Page</title></head><body><p>Hi</p></body></html>";
        assert_eq!(
            parse_feed(html, "https://example.com/").unwrap_err(),
            NOT_A_FEED
        );
        assert_eq!(
            parse_feed("plain text", "https://example.com/").unwrap_err(),
            NOT_A_FEED
        );
        assert_eq!(
            parse_feed(
                "<rss><channel><item></channel></rss>",
                "https://example.com/"
            )
            .unwrap_err(),
            NOT_A_FEED
        );
    }

    fn item(id: &str, link: &str, published: Option<i64>) -> FeedItem {
        FeedItem {
            id: id.into(),
            title: id.into(),
            link: link.into(),
            source: "S".into(),
            published,
            summary: String::new(),
        }
    }

    #[test]
    fn fresh_items_are_recent_one_per_link_newest_first_and_capped() {
        let hour = 3_600_000;
        let now = 100 * hour;
        let items = vec![
            item("old", "https://x/old", Some(now - 30 * hour)),
            item("a", "https://x/a", Some(now - 2 * hour)),
            item("undated", "https://x/u", None),
            item("b", "https://x/b", Some(now - hour)),
            item("a-again", "https://x/a", Some(now - 3 * hour)),
        ];
        let fresh = fresh_items(items.clone(), 24, now, 10);
        let ids: Vec<&str> = fresh.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a", "undated"]);
        assert_eq!(fresh_items(items, 24, now, 1).len(), 1);
    }

    #[test]
    fn plain_text_drops_tags_and_decodes_entities() {
        assert_eq!(plain_text("<p>a</p><p>b &amp; c&nbsp;d</p>"), "a b & c d");
        assert_eq!(plain_text("AT&T rocks"), "AT&T rocks");
    }
}
