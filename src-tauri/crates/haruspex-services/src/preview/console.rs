//! What a previewed page logged, for the Code tab's `preview_console`.
//!
//! A server made [`super::PreviewServer::with_console`] adds one script,
//! `bridge.js`, to every HTML page its loopback listener serves. The script
//! sends what the page logs (console calls, uncaught errors, rejected
//! promises, files that failed to load) back to
//! `POST /<token>/.haruspex/console`, and each session keeps the lines of the
//! page it loaded last. The `.haruspex` folder can't clash with a file of
//! the session's own, since hidden names are never served.
//!
//! The lines are the page's, so they're no more trusted than the page is:
//! the tool hands them to the model as the page's output.

use serde::Deserialize;

/// The script, at `<token>/.haruspex/bridge.js`. It also does the agent's
/// actions: see `drive`.
pub(super) const SCRIPT_PATH: &str = ".haruspex/bridge.js";
/// Where it sends lines, at `<token>/.haruspex/console`.
pub(super) const POST_PATH: &str = ".haruspex/console";
pub(super) const SCRIPT: &str = include_str!("bridge.js");

/// The most lines a session keeps from one load; later ones are counted.
const MAX_ENTRIES: usize = 200;
/// The longest line kept, in characters.
const MAX_TEXT: usize = 4000;
/// The largest batch the server reads.
pub(super) const MAX_BODY: usize = 256 * 1024;

/// One line the page logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleEntry {
    /// `log`, `info`, `warn`, `error` or `debug`.
    pub level: String,
    pub text: String,
}

/// What a session's page logged since it last loaded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsoleLog {
    /// The page, relative to the session's folder, with its query; empty
    /// until a page with the bridge has loaded.
    pub page: String,
    /// How many times a page has loaded since the session was first served.
    pub loads: u32,
    pub entries: Vec<ConsoleEntry>,
    /// Lines after the first [`MAX_ENTRIES`] of this load, not kept.
    pub dropped: u32,
}

/// One message from the bridge.
#[derive(Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
enum Incoming {
    Load {
        page: String,
    },
    Log {
        level: String,
        text: String,
    },
    #[serde(other)]
    Other,
}

const LEVELS: &[&str] = &["log", "info", "warn", "error", "debug"];

impl ConsoleLog {
    /// Take a batch the bridge sent for `token`'s pages. A batch that doesn't
    /// parse is dropped whole.
    pub(super) fn take(&mut self, token: &str, body: &[u8]) {
        let Ok(batch) = serde_json::from_slice::<Vec<Incoming>>(body) else {
            return;
        };
        for m in batch {
            match m {
                Incoming::Load { page } => {
                    self.page = page_under(token, &page);
                    self.loads = self.loads.saturating_add(1);
                    self.entries.clear();
                    self.dropped = 0;
                }
                Incoming::Log { level, text } => {
                    if self.entries.len() >= MAX_ENTRIES {
                        self.dropped = self.dropped.saturating_add(1);
                        continue;
                    }
                    let level = if LEVELS.contains(&level.as_str()) {
                        level
                    } else {
                        "log".to_string()
                    };
                    let text = match text.char_indices().nth(MAX_TEXT) {
                        Some((cut, _)) => format!("{}…", &text[..cut]),
                        None => text,
                    };
                    self.entries.push(ConsoleEntry { level, text });
                }
                Incoming::Other => {}
            }
        }
    }
}

/// `page` (`/<token>/a%20b.html?_r=2`) as a path in the session's folder
/// (`a b.html`), keeping a query other than the window's reload counter.
fn page_under(token: &str, page: &str) -> String {
    let (path, query) = page.split_once('?').unwrap_or((page, ""));
    let path = path
        .trim_start_matches('/')
        .strip_prefix(token)
        .map(|p| p.trim_start_matches('/'))
        .unwrap_or(path);
    let path = urlencoding::decode(path)
        .map(|p| p.into_owned())
        .unwrap_or_else(|_| path.to_string());
    let query: Vec<&str> = query
        .split('&')
        .filter(|q| !q.is_empty() && !q.starts_with("_r="))
        .collect();
    if query.is_empty() {
        path
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

/// `html` with a `<script>` of `src` as early as it can go: just inside
/// `<head>`, else after `<html>` or the doctype, else first. The page's own
/// scripts then run after it, so their first lines are caught.
pub(super) fn inject(html: &[u8], src: &str) -> Vec<u8> {
    let tag = format!("<script src=\"{src}\"></script>");
    let at = after_open_tag(html, b"<head")
        .or_else(|| after_open_tag(html, b"<html"))
        .or_else(|| after_open_tag(html, b"<!doctype"))
        .unwrap_or(0);
    let mut out = Vec::with_capacity(html.len() + tag.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// The index just past the `>` of the first `name` tag (ASCII case
/// ignored), where `name` is followed by `>` or whitespace.
fn after_open_tag(html: &[u8], name: &[u8]) -> Option<usize> {
    let n = name.len();
    let mut i = 0;
    while i + n <= html.len() {
        if html[i..i + n].eq_ignore_ascii_case(name) {
            let next = html.get(i + n).copied();
            if matches!(next, Some(b'>') | Some(b' ' | b'\t' | b'\n' | b'\r')) {
                let close = html[i + n..].iter().position(|&b| b == b'>')?;
                return Some(i + n + close + 1);
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(b: Vec<u8>) -> String {
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn the_script_goes_inside_head_or_as_early_as_it_can() {
        let tag = "<script src=\"/t/.haruspex/bridge.js\"></script>";
        let src = "/t/.haruspex/bridge.js";
        assert_eq!(
            s(inject(
                b"<!DOCTYPE html><HTML lang=en><Head><title>x</title>",
                src
            )),
            format!("<!DOCTYPE html><HTML lang=en><Head>{tag}<title>x</title>")
        );
        assert_eq!(
            s(inject(b"<html><header>h</header>", src)),
            format!("<html>{tag}<header>h</header>"),
            "<header> is not <head>"
        );
        assert_eq!(
            s(inject(b"<!doctype html>\n<p>x</p>", src)),
            format!("<!doctype html>{tag}\n<p>x</p>")
        );
        assert_eq!(s(inject(b"<p>x</p>", src)), format!("{tag}<p>x</p>"));
        assert_eq!(s(inject(b"", src)), tag);
    }

    #[test]
    fn a_load_starts_a_new_log_and_names_the_page() {
        let mut log = ConsoleLog::default();
        log.take(
            "tok",
            br#"[{"k":"load","page":"/tok/site/my%20page.html?_r=3&x=1"},
                 {"k":"log","level":"error","text":"boom"},
                 {"k":"log","level":"weird","text":"w"},
                 {"k":"nope"}]"#,
        );
        assert_eq!(log.page, "site/my page.html?x=1");
        assert_eq!(log.loads, 1);
        assert_eq!(
            log.entries,
            vec![
                ConsoleEntry {
                    level: "error".into(),
                    text: "boom".into()
                },
                ConsoleEntry {
                    level: "log".into(),
                    text: "w".into()
                }
            ]
        );
        log.take(
            "tok",
            br#"[{"k":"load","page":"/tok/site/index.html?_r=4"}]"#,
        );
        assert_eq!(log.page, "site/index.html");
        assert_eq!(log.loads, 2);
        assert!(log.entries.is_empty());
    }

    #[test]
    fn a_noisy_page_is_capped_and_a_bad_batch_is_dropped() {
        let mut log = ConsoleLog::default();
        let line = r#"{"k":"log","level":"log","text":"x"}"#;
        let batch = format!("[{}]", vec![line; MAX_ENTRIES + 5].join(","));
        log.take("t", batch.as_bytes());
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert_eq!(log.dropped, 5);
        log.take("t", b"not json");
        assert_eq!(log.entries.len(), MAX_ENTRIES);

        let mut log = ConsoleLog::default();
        let long = "é".repeat(MAX_TEXT + 10);
        let batch = format!(r#"[{{"k":"log","level":"log","text":"{long}"}}]"#);
        log.take("t", batch.as_bytes());
        assert_eq!(log.entries[0].text.chars().count(), MAX_TEXT + 1);
    }
}
