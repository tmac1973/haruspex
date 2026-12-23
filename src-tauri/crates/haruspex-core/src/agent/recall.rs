//! `recall_result`: the exact text of a tool result the context fit trimmed
//! from this turn's prompt, by the id its stub gives.
//!
//! A page at a time, or only the lines that hold a word, so one recall does
//! not fill the window the trim just freed. `offset` and `limit` count lines
//! from 1, as `fs_read_text`'s do (#1022).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::agent::context_budget::{RecallArchive, RECALL_TOOL};
use crate::agent::token_estimate::{estimate_tokens, TOKEN_BYTES_RATIO};
use crate::tools::ToolOutput;

/// The most one call returns, in bytes (about 4.5K tokens).
const PAGE_BYTES: usize = 16_000;
/// The least a page is cut to when the round has little room left.
const MIN_PAGE_BYTES: usize = 2_000;
/// Lines kept on each side of a match.
const CONTEXT_LINES: usize = 2;
/// A longer line reads as several, or nothing could reach its end.
const MAX_LINE_BYTES: usize = 1_500;

/// Handle `recall_result({ id, offset, limit, pattern })`.
pub fn execute_recall_result(args: &Value, archive: &mut RecallArchive) -> ToolOutput {
    if archive.is_empty() {
        return ToolOutput::err(
            "Error: nothing has been trimmed this turn, so there is nothing to recall.",
        );
    }
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let Some((label, text)) = archive.get(id).cloned() else {
        return ToolOutput::err(format!(
            "Error: no trimmed result \"{id}\". Ids come from this turn's stubs and last only for this turn."
        ));
    };
    let head = format!("{RECALL_TOOL} id=\"{id}\" ({label})");
    let lines = readable_lines(&text);
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let limit = line_arg(args.get("limit"));
    let read = |cap: usize| match pattern {
        Some(pattern) => matching(&head, &lines, pattern, cap),
        None => page(
            &head,
            id,
            &lines,
            line_arg(args.get("offset")).unwrap_or(1),
            limit,
            cap,
        ),
    };

    let room = (archive.room_left().min(PAGE_BYTES) as f64 * TOKEN_BYTES_RATIO) as usize;
    let out = if room >= MIN_PAGE_BYTES {
        read(room.min(PAGE_BYTES))
    } else if !archive.recalled_this_round() {
        // The round's first recall always gets something, so the model is
        // never stuck when the prompt is already near the trim point.
        read(MIN_PAGE_BYTES)
    } else {
        // A narrow recall may still fit in what is left (#1317).
        let out = read(PAGE_BYTES);
        let needs = estimate_tokens(&out);
        if needs > archive.room_left() {
            let narrowed = pattern.is_some() || limit.is_some();
            return ToolOutput::err(no_room(id, archive.room_left(), needs, narrowed));
        }
        out
    };
    archive.spend(estimate_tokens(&out));
    ToolOutput::ok(out)
}

/// Why a recall was refused, with the numbers to do better.
fn no_room(id: &str, left: usize, needs: usize, narrowed: bool) -> String {
    let room = format!(
        "Not read: this step's recalls used the room the context has (about {left} tokens left)"
    );
    // Already narrowed: asking for that again sent a model in circles (#1317).
    if narrowed {
        return format!(
            "{room}, and this part is about {needs} tokens. Recall \"{id}\" in a later step, by itself."
        );
    }
    let page = (PAGE_BYTES as f64 / TOKEN_BYTES_RATIO).round();
    format!(
        "{room}. A whole page is about {page} tokens. Recall \"{id}\" in a later step, by itself, or with pattern or a small limit."
    )
}

/// A positive whole number a model sent, as a number or as text.
fn line_arg(value: Option<&Value>) -> Option<usize> {
    let n = match value? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    (n >= 1.0).then_some(n as usize)
}

/// `text`'s lines, with one longer than `MAX_LINE_BYTES` in pieces.
fn readable_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    for mut line in text.split('\n') {
        while line.len() > MAX_LINE_BYTES {
            let mut end = MAX_LINE_BYTES;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            let (piece, rest) = line.split_at(end);
            lines.push(piece);
            line = rest;
        }
        lines.push(line);
    }
    lines
}

fn page(
    head: &str,
    id: &str,
    lines: &[&str],
    offset: usize,
    limit: Option<usize>,
    cap: usize,
) -> String {
    let total = lines.len();
    let start = offset.min(total);
    let stop = limit.map_or(total, |n| total.min((start - 1).saturating_add(n)));
    let mut body = String::new();
    let mut last = start - 1;
    for line in &lines[start - 1..stop] {
        // The first line always fits: `MAX_LINE_BYTES` is under any page.
        if !body.is_empty() && body.len() + line.len() + 1 > cap {
            break;
        }
        body.push_str(line);
        body.push('\n');
        last += 1;
    }
    let more = if last < total {
        format!("\n[More: {RECALL_TOOL} id=\"{id}\" offset={}]", last + 1)
    } else {
        String::new()
    };
    format!("{head}, lines {start}–{last} of {total}:\n\n{body}{more}")
}

fn matching(head: &str, lines: &[&str], pattern: &str, cap: usize) -> String {
    let needle = pattern.to_lowercase();
    let mut keep = BTreeSet::new();
    let mut hits = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.to_lowercase().contains(&needle) {
            hits += 1;
            keep.extend(i.saturating_sub(CONTEXT_LINES)..=(i + CONTEXT_LINES).min(lines.len() - 1));
        }
    }
    let mut out = format!(
        "{head}: {hits} of {} lines contain \"{pattern}\".",
        lines.len()
    );
    if hits == 0 {
        if pattern.contains(|c| ".*+?^$()[]{}|\\".contains(c)) {
            out.push_str(" pattern is plain text, not a regex.");
        }
        return out;
    }
    let mut last = None;
    for i in keep {
        let gap = if last.is_some_and(|last| i > last + 1) {
            "\n--"
        } else {
            ""
        };
        let line = format!("{gap}\n{}: {}", i + 1, lines[i]);
        if out.len() + line.len() > cap {
            out.push_str("\n[Cut: narrow the pattern, or read lines with offset and limit.]");
            break;
        }
        out.push_str(&line);
        last = Some(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn archive(text: &str) -> RecallArchive {
        let mut archive = RecallArchive::new();
        archive.store("run_command(npm test)".into(), text.into());
        archive
    }

    fn log(lines: usize) -> String {
        (1..=lines)
            .map(|i| format!("line {i} of the log"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_range_of_lines_reads_back_from_the_middle() {
        let mut a = archive(&log(2_000));
        let out =
            execute_recall_result(&json!({ "id": "r1", "offset": 1_000, "limit": 3 }), &mut a);
        assert_eq!(
            out.content,
            "recall_result id=\"r1\" (run_command(npm test)), lines 1000–1002 of 2000:\n\n\
             line 1000 of the log\nline 1001 of the log\nline 1002 of the log\n\n\
             [More: recall_result id=\"r1\" offset=1003]"
        );
    }

    #[test]
    fn pages_reach_the_end_even_of_one_long_line() {
        for text in [log(3_000), "字".repeat(20_000)] {
            let mut a = archive(&text);
            let mut offset = 1;
            let mut pages = 0;
            loop {
                let out = execute_recall_result(&json!({ "id": "r1", "offset": offset }), &mut a);
                assert!(out.content.len() < PAGE_BYTES + 300);
                pages += 1;
                match out.content.rsplit_once("offset=") {
                    Some((_, next)) => offset = next.trim_end_matches(']').parse().unwrap(),
                    None => break,
                }
            }
            assert!((2..10).contains(&pages), "{pages}");
        }
    }

    #[test]
    fn a_word_gives_its_lines_numbered_with_two_around_each() {
        let mut a = archive(&log(500));
        let out = execute_recall_result(&json!({ "id": "r1", "pattern": "LINE 250 " }), &mut a);
        assert!(out.content.contains("1 of 500 lines"));
        assert!(out.content.contains("\n248: line 248"));
        assert!(out.content.ends_with("252: line 252 of the log"));
        let none = execute_recall_result(&json!({ "id": "r1", "pattern": "a.*b" }), &mut a);
        assert!(none.content.ends_with("not a regex."));
    }

    #[test]
    fn one_round_reads_back_only_what_fits() {
        let mut a = archive(&log(3_000));
        a.start_round(Some(1_000));
        let first = execute_recall_result(&json!({ "id": "r1" }), &mut a);
        assert!(first.content.len() < 3_800, "{}", first.content.len());
        let second = execute_recall_result(&json!({ "id": "r1", "offset": 900 }), &mut a);
        assert!(second.is_error && second.content.starts_with("Not read"));
        a.start_round(Some(1_000));
        assert!(!execute_recall_result(&json!({ "id": "r1" }), &mut a).is_error);
        // The first of a round gets something with no room at all.
        a.start_round(Some(0));
        assert!(!execute_recall_result(&json!({ "id": "r1" }), &mut a).is_error);
    }

    #[test]
    fn an_unknown_id_is_an_error() {
        let mut a = archive("x");
        assert!(execute_recall_result(&json!({ "id": "r9" }), &mut a).is_error);
        assert!(execute_recall_result(&json!({}), &mut RecallArchive::new()).is_error);
    }

    #[test]
    fn a_page_read_back_and_trimmed_again_keeps_its_first_id() {
        let whole = log(3_000);
        let mut a = archive(&whole);
        let page = execute_recall_result(&json!({ "id": "r1", "limit": 5 }), &mut a);
        assert_eq!(a.keep("recall_result(r1)", &page.content), "r1");
        assert_eq!(a.get("r1").unwrap().1, whole);
    }
}
