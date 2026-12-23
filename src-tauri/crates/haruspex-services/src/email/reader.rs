//! A message as Home's email reader shows it: the normalized view the tools
//! read, and the HTML part as the sender wrote it.
//!
//! The HTML is for a person, never the model: `email_read_full` stays text.
//! Pictures the HTML names by `cid:` travel in the same message, so they are
//! put in as `data:` addresses; the window has no other way to reach them.
//! Pictures on the web are the window's to block.

use base64::Engine as _;
use mail_parser::decoders::html::text_to_html;
use mail_parser::{Message, MessageParser, PartKind};
use serde::Serialize;

use super::body::MAX_HTML_BYTES;
use super::parser::{parse_rfc5322, NormalizedMessage};

/// The most inline-picture bytes put into one message's HTML.
const MAX_INLINE_BYTES: usize = 8 * 1024 * 1024;

/// The reader's view of one message.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderMessage {
    #[serde(flatten)]
    pub message: NormalizedMessage,
    /// The HTML part, with its `cid:` pictures inlined. Absent for a
    /// text-only message, one too large to download whole, or an HTML part
    /// over [`MAX_HTML_BYTES`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
}

impl From<NormalizedMessage> for ReaderMessage {
    fn from(message: NormalizedMessage) -> Self {
        ReaderMessage {
            message,
            html: None,
        }
    }
}

/// [`parse_rfc5322`], with the HTML part as well.
pub fn parse_for_reader(
    bytes: &[u8],
    account_id: String,
    account_label: String,
    message_id: String,
) -> Result<ReaderMessage, String> {
    let message = parse_rfc5322(bytes, account_id, account_label, message_id)?;
    let html = MessageParser::default()
        .parse(bytes)
        .and_then(|parsed| html_of(&parsed));
    Ok(ReaderMessage { message, html })
}

/// The message's own HTML, every part of it: a picture in the middle splits
/// it in two. None for a message with only text; text beside HTML, such as a
/// mailing list's footer, is put in as HTML.
fn html_of(parsed: &Message<'_>) -> Option<String> {
    let parts: Vec<_> = parsed.root().html_body().collect();
    if !parts.iter().any(|p| matches!(p.kind(), PartKind::Html)) {
        return None;
    }
    let html = parts
        .iter()
        .filter_map(|p| match p.kind() {
            PartKind::Html => p.html_utf8(),
            PartKind::Text => p.text().map(|t| text_to_html(&t).into()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if html.trim().is_empty() || html.len() > MAX_HTML_BYTES {
        return None;
    }
    Some(inline_cid_pictures(&html, parsed))
}

/// Replace each `cid:` the HTML names with the picture's bytes as a `data:`
/// address, while they fit in [`MAX_INLINE_BYTES`]. A Content-ID with no
/// picture is left as it is, and shows as a missing picture.
fn inline_cid_pictures(html: &str, parsed: &Message<'_>) -> String {
    if !html.contains("cid:") {
        return html.to_string();
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut out = html.to_string();
    let mut budget = MAX_INLINE_BYTES;
    for part in parsed.parts() {
        if !matches!(part.kind(), PartKind::Binary | PartKind::InlineBinary) {
            continue;
        }
        let Some(cid) = part.content_id().map(str::trim) else {
            continue;
        };
        let cid = cid.trim_start_matches('<').trim_end_matches('>');
        let Some(mime) = picture_type(&part) else {
            continue;
        };
        let needle = format!("cid:{cid}");
        if cid.is_empty() || whole_ids(&out, &needle).next().is_none() {
            continue;
        }
        let bytes = part.decoded();
        let Some(left) = budget.checked_sub(bytes.len()) else {
            continue;
        };
        budget = left;
        let data = format!("data:{mime};base64,{}", b64.encode(&bytes));
        out = replace_ids(&out, &needle, &data);
    }
    out
}

/// Where `needle` (`cid:` and an id) stands in `html` as a whole id: not
/// `cid:image1` inside `cid:image10`.
fn whole_ids<'a>(html: &'a str, needle: &'a str) -> impl Iterator<Item = usize> + 'a {
    let in_id = |c: char| c.is_alphanumeric() || "@.-_+=$%~".contains(c);
    html.match_indices(needle)
        .map(|(at, _)| at)
        .filter(move |at| !html[at + needle.len()..].starts_with(in_id))
}

fn replace_ids(html: &str, needle: &str, with: &str) -> String {
    let mut out = String::with_capacity(html.len() + with.len());
    let mut from = 0;
    for at in whole_ids(html, needle) {
        out.push_str(&html[from..at]);
        out.push_str(with);
        from = at + needle.len();
    }
    out.push_str(&html[from..]);
    out
}

/// The part's MIME type when it is a picture a webview shows; never SVG,
/// which can carry script.
fn picture_type(part: &mail_parser::MessagePart<'_>) -> Option<String> {
    let ct = part.content_type()?;
    if !ct.ctype().eq_ignore_ascii_case("image") {
        return None;
    }
    let sub = ct.subtype()?.to_ascii_lowercase();
    matches!(
        sub.as_str(),
        "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp" | "avif"
    )
    .then(|| format!("image/{sub}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(raw: &str) -> ReaderMessage {
        parse_for_reader(raw.as_bytes(), "a".into(), "A".into(), "1:2".into()).unwrap()
    }

    #[test]
    fn a_text_only_message_has_no_html() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\nContent-Type: text/plain\r\n\r\nJust text.\r\n",
        );
        assert_eq!(m.html, None);
        assert_eq!(m.message.body, "Just text.");
    }

    #[test]
    fn the_html_part_comes_with_the_text() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\n\
Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/plain\r\n\r\nPlain words\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<p>Rich <b>words</b></p>\r\n\
--b--\r\n",
        );
        assert_eq!(m.message.body, "Plain words");
        assert!(m.html.unwrap().contains("<b>words</b>"));
    }

    #[test]
    fn a_cid_picture_is_inlined_and_svg_is_not() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\n\
Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo@x\"><img src=\"cid:art@x\">\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\n\
Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n\
--b\r\nContent-Type: image/svg+xml\r\nContent-ID: <art@x>\r\n\r\n<svg></svg>\r\n\
--b--\r\n",
        );
        let html = m.html.unwrap();
        assert!(html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""));
        assert!(html.contains("cid:art@x"));
    }

    #[test]
    fn a_picture_is_not_put_in_for_an_id_that_only_starts_like_its_own() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\n\
Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:image1\"><img src=\"cid:image10\"><img src='cid:image11'>\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <image1>\r\n\
Content-Transfer-Encoding: base64\r\n\r\nAAAA\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <image10>\r\n\
Content-Transfer-Encoding: base64\r\n\r\nBBBB\r\n\
--b--\r\n",
        );
        assert_eq!(
            m.html.unwrap().trim(),
            "<img src=\"data:image/png;base64,AAAA\"><img src=\"data:image/png;base64,BBBB\"><img src='cid:image11'>"
        );
    }

    #[test]
    fn html_and_text_after_a_picture_are_shown() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<p>The plan.</p>\r\n\
--b\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\r\nx\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<p>Pay by Friday.</p>\r\n\
--b\r\nContent-Type: text/plain\r\n\r\nList <footer>\r\n\
--b--\r\n",
        );
        let html = m.html.unwrap();
        assert!(html.contains("<p>The plan.</p>"), "{html}");
        assert!(html.contains("<p>Pay by Friday.</p>"), "{html}");
        assert!(html.contains("List &lt;footer&gt;"), "{html}");
    }

    #[test]
    fn the_html_serializes_beside_the_message_fields() {
        let m = read(
            "From: a@example.com\r\nSubject: Hi\r\nContent-Type: text/html\r\n\r\n<p>x</p>\r\n",
        );
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["subject"], "Hi");
        assert!(v["html"].as_str().unwrap().contains("<p>x</p>"));
    }
}
