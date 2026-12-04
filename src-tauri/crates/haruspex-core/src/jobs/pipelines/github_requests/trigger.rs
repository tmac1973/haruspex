//! Reading `/haruspex <verb> [notes]` out of an issue comment, and the hidden
//! markers Haruspex puts in its own comments. Every comment Haruspex posts
//! carries an HTML comment starting `<!-- haruspex`, so a poll can tell its
//! own claims and results from the owner's triggers, even when one quotes a
//! trigger back. The window's `trigger.ts`.

use std::sync::OnceLock;

use regex::Regex;

/// In every comment Haruspex posts.
pub const MARKER: &str = "<!-- haruspex -->";
const MARKER_PREFIX: &str = "<!-- haruspex";
const TRIGGER: &str = "/haruspex";

fn claim_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<!-- haruspex claim:(\d+) nonce:([\w-]+) -->").unwrap())
}

fn post_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<!-- haruspex post:([\w-]+) -->").unwrap())
}

/// Marks a "picked up" comment: which trigger it claims, and which computer's
/// run posted it.
pub fn claim_marker(comment_id: i64, nonce: &str) -> String {
    format!("<!-- haruspex claim:{comment_id} nonce:{nonce} -->")
}

/// Marks a result comment, so a retried post can find the one that landed.
pub fn post_marker(nonce: &str) -> String {
    format!("<!-- haruspex post:{nonce} -->")
}

/// A claim's trigger comment id and nonce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub comment_id: i64,
    pub nonce: String,
}

pub fn parse_claim(body: &str) -> Option<Claim> {
    let c = claim_re().captures(body)?;
    Some(Claim {
        comment_id: c[1].parse().ok()?,
        nonce: c[2].to_string(),
    })
}

pub fn parse_post(body: &str) -> Option<String> {
    post_re().captures(body).map(|c| c[1].to_string())
}

/// One of Haruspex's own comments. These are never triggers.
pub fn is_haruspex_comment(body: &str) -> bool {
    body.contains(MARKER_PREFIX)
}

/// A trigger comment's request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// The word after `/haruspex`, lowercased; empty when there is none.
    pub verb: String,
    /// The rest of the trigger line and the rest of the comment, trimmed.
    pub notes: String,
}

/// A fence's opening run (three or more backticks or tildes), if the line
/// starts one.
fn fence_of(line: &str) -> Option<&str> {
    let first = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = line.len() - line.trim_start_matches(first).len();
    (run >= 3).then(|| &line[..run])
}

fn starts_trigger(line: &str) -> bool {
    line.get(..TRIGGER.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(TRIGGER))
        && line[TRIGGER.len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
}

/// The comment's trigger: the first line that starts with `/haruspex` (any
/// case, after trimming) outside a fenced code block and a `>` quote. `None`
/// when there is none, or when the comment is one of Haruspex's own.
pub fn parse_trigger(body: &str) -> Option<Trigger> {
    if is_haruspex_comment(body) {
        return None;
    }
    let lines: Vec<&str> = body
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut fence: Option<&str> = None;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        let open = fence_of(line);
        if let Some(f) = fence {
            if open.is_some_and(|o| o.as_bytes()[0] == f.as_bytes()[0] && o.len() >= f.len()) {
                fence = None;
            }
            continue;
        }
        if open.is_some() {
            fence = open;
            continue;
        }
        if line.starts_with('>') || !starts_trigger(line) {
            continue;
        }
        let rest = line[TRIGGER.len()..].trim();
        let word = rest.split_whitespace().next().unwrap_or("");
        let same_line = rest[word.len()..].trim();
        let others = lines
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, l)| *l)
            .collect::<Vec<_>>()
            .join("\n");
        let notes = [same_line, others.trim()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        return Some(Trigger {
            verb: word.to_lowercase(),
            notes,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(verb: &str, notes: &str) -> Option<Trigger> {
        Some(Trigger {
            verb: verb.into(),
            notes: notes.into(),
        })
    }

    #[test]
    fn a_trigger_line_gives_the_verb_and_the_notes() {
        assert_eq!(parse_trigger("/haruspex investigate"), t("investigate", ""));
        assert_eq!(
            parse_trigger("Hi\n/HARUSPEX Fix the parser please\nthanks"),
            t("fix", "the parser please\n\nHi\nthanks")
        );
        assert_eq!(parse_trigger("  /haruspex"), t("", ""));
        assert_eq!(parse_trigger("/haruspex\r\nmore"), t("", "more"));
    }

    #[test]
    fn quotes_fences_and_lookalikes_are_not_triggers() {
        assert_eq!(parse_trigger("> /haruspex fix"), None);
        assert_eq!(parse_trigger("```\n/haruspex fix\n```"), None);
        assert_eq!(parse_trigger("~~~~\n/haruspex fix\n~~~\n"), None);
        assert_eq!(
            parse_trigger("```\nx\n```\n/haruspex investigate"),
            t("investigate", "```\nx\n```")
        );
        assert_eq!(parse_trigger("/haruspexfix"), None);
        assert_eq!(parse_trigger("say /haruspex fix"), None);
        assert_eq!(parse_trigger(&format!("{MARKER}\n/haruspex fix")), None);
    }

    #[test]
    fn markers_round_trip() {
        let body = format!("{}\nPicked up.", claim_marker(42, "a-b-1"));
        assert_eq!(
            parse_claim(&body),
            Some(Claim {
                comment_id: 42,
                nonce: "a-b-1".into()
            })
        );
        assert_eq!(parse_post(&post_marker("n-1")), Some("n-1".into()));
        assert!(is_haruspex_comment(&post_marker("x")));
        assert_eq!(parse_claim("nothing"), None);
    }
}
