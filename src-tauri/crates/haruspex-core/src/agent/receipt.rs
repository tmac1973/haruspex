//! A few facts read off a tool result, for the stub that stands in for it
//! once the context fit trims it: its size, how a command ended, a test
//! run's totals, the first error, a page's address. Often enough to go on
//! without reading the result back. Read by code, never a model.

use std::sync::OnceLock;

use regex::Regex;

const MAX_RECEIPT_CHARS: usize = 320;
const MAX_LINE_CHARS: usize = 160;

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| Regex::new($pattern).unwrap())
    }};
}

/// What `text` says about itself, in one short line.
pub fn receipt_for(text: &str) -> String {
    let facts: Vec<String> = [
        Some(size(text)),
        source(text),
        exit_status(text),
        test_totals(text),
        first_error(text),
    ]
    .into_iter()
    .flatten()
    .collect();
    clip(&format!("{}.", facts.join(". ")), MAX_RECEIPT_CHARS)
}

fn clip(line: &str, max: usize) -> String {
    let line = line.trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    line.chars().take(max - 1).chain(['…']).collect()
}

fn size(text: &str) -> String {
    let lines = text.split('\n').count();
    let amount = if text.len() < 1024 {
        format!("{} B", text.len())
    } else {
        format!("{:.1} KB", text.len() as f64 / 1024.0)
    };
    format!(
        "{lines} line{}, {amount}",
        if lines == 1 { "" } else { "s" }
    )
}

/// The `[Source: url]` header of a fetched page.
fn source(text: &str) -> Option<String> {
    let found = regex!(r"^\[Source: ([^\]\s]+)\]").captures(text)?;
    Some(format!("Source: {}", clip(&found[1], 120)))
}

/// `run_command`'s first line, or how a killed command ended.
fn exit_status(text: &str) -> Option<String> {
    if let Some(found) = regex!(r"(?m)^Exit code: (-?\d+|none|unknown)").captures(text) {
        return Some(format!("Exit code {}", &found[1]));
    }
    regex!(r"(?m)^Command (killed|interrupted)")
        .captures(text)
        .map(|found| format!("Command {}", &found[1]))
}

/// A test runner's totals, from the last line that has any (pytest, vitest
/// and cargo all write `86 passed` and `1 failed`).
fn test_totals(text: &str) -> Option<String> {
    let line = text
        .lines()
        .rev()
        .find(|line| regex!(r"\b\d+ (passed|failed)\b").is_match(line))?;
    let counts: Vec<&str> = regex!(r"\b\d+ (?:passed|failed|errors?|skipped)\b")
        .find_iter(line)
        .map(|m| m.as_str())
        .collect();
    Some(format!("Tests: {}", counts.join(", ")))
}

/// The first line that reports an error. A summary that counts none is not one.
fn first_error(text: &str) -> Option<String> {
    let error = regex!(
        r"(^|[\s:\[(])(error\b|Error:|ERROR\b|FAILED\b|FAIL\b|panicked at|Traceback \(most recent)|\b[A-Z][A-Za-z0-9]*(Error|Exception):"
    );
    let line = text
        .lines()
        .find(|l| error.is_match(l) && !regex!(r"\b0 (failed|errors?)\b").is_match(l))?;
    Some(format!("First error: «{}»", clip(line, MAX_LINE_CHARS)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_says_how_it_ended_and_what_failed() {
        let out = "Exit code: 1 (812ms)\nrunning 2 tests\nerror: assertion failed\ntest result: FAILED. 86 passed; 1 failed; 0 ignored";
        assert_eq!(
            receipt_for(out),
            "4 lines, 112 B. Exit code 1. Tests: 86 passed, 1 failed. First error: «error: assertion failed»."
        );
    }

    #[test]
    fn a_page_gives_its_address_and_plain_text_only_its_size() {
        assert_eq!(
            receipt_for("[Source: https://a.example/x]\nwords"),
            "2 lines, 35 B. Source: https://a.example/x."
        );
        assert_eq!(receipt_for("words"), "1 line, 5 B.");
        assert_eq!(
            receipt_for("Tests: 0 failed, 3 passed"),
            "1 line, 25 B. Tests: 0 failed, 3 passed."
        );
    }

    #[test]
    fn a_receipt_stays_short() {
        let long = format!("Error: {}", "字".repeat(4_000));
        assert!(receipt_for(&long).chars().count() <= MAX_RECEIPT_CHARS);
    }
}
