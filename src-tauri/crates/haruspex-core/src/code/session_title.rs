//! Naming a Code session: one small model call after its first real turn,
//! with the first message itself as the fallback.
//!
//! Core does it, not the page that sent the turn, so a session started from
//! a phone that closed its tab still gets a name. The page says what to name
//! the session from (`CodeSendTurnRequest::name_from`: the message, or the
//! skill it ran); core names it once the turn ends, on the backend the turn
//! ran on, and tells every page with
//! `CoreEvent::CodeSessionRenamed`.
//!
//! The call queues for an inference slot like any turn, so it waits behind
//! running turns instead of racing them. No tools, and reasoning off where
//! the model can turn it off.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::agent::parser::strip_think_blocks;
use crate::agent::types::AgentTurnConfig;
use crate::core::HaruspexCore;
use crate::db::code_sessions::CodeSessionMetaPatch;
use crate::events::CoreEvent;
use crate::inference::BackendDescriptor;
use crate::tools::HeadlessInteractionDelegate;

/// Longest title, generated or taken from the message.
pub const TITLE_MAX: usize = 60;
/// Room for six words, and for the thinking of a model that can't stop it:
/// one took up to 2,513 tokens over a title. A model that answers at once
/// ends long before.
const TITLE_TOKENS: u32 = 4096;
/// How much of the first message the model is shown.
const MESSAGE_MAX: usize = 2000;

const SYSTEM_PROMPT: &str = "You name coding sessions. Reply with a title of 3 to 6 plain words \
     saying what the request is about. No quotes, no trailing period, no preamble: only the title.";

/// The first `max` characters of `s`, never cutting one in half.
fn take_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// A title from the first message: one line, at most [`TITLE_MAX`] characters.
pub fn title_from_message(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    take_chars(&one_line, TITLE_MAX).trim_end().to_string()
}

/// The model's reply as a title: reasoning, quotes, a `Title:` label and a
/// trailing period removed, first line only, at most [`TITLE_MAX`]
/// characters. Empty when nothing is left.
pub fn clean_title(reply: &str) -> String {
    let stripped = strip_think_blocks(reply);
    let line = stripped
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let lower = line.to_lowercase();
    let mut t = line;
    for label in ["session title:", "title:"] {
        if lower.starts_with(label) {
            t = &line[label.len()..];
            break;
        }
    }
    // `Title :` with a space before the colon, as some models write it.
    if t == line {
        if let Some(rest) = lower
            .strip_prefix("title")
            .and_then(|r| r.trim_start().strip_prefix(':'))
        {
            t = &line[line.len() - rest.len()..];
        }
    }
    let t: String = t
        .chars()
        .filter(|c| !matches!(c, '"' | '“' | '”' | '`' | '*'))
        .collect();
    let t = t.trim().trim_matches(|c| matches!(c, '\'' | '‘' | '’'));
    let t = t.trim_end_matches(['.', '。']);
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    take_chars(&t, TITLE_MAX).trim_end().to_string()
}

fn user_message(from: &str) -> String {
    format!(
        "Title this coding session. Its first request:\n\n{}",
        take_chars(from, MESSAGE_MAX)
    )
}

/// A stored title the session keeps: anything but blank or a slash command
/// (`isUnsetTitle` in the window).
fn is_set(title: &str) -> bool {
    let t = title.trim();
    !t.is_empty() && !t.starts_with('/')
}

fn has_title(user: &crate::db::UserDb, session_id: &str) -> bool {
    user.load_code_session(session_id)
        .map(|row| is_set(&row.title))
        .unwrap_or(true)
}

/// Name `session_id` from `from` unless it already has a name: the model's
/// title, else the message's first line. Never fails; a problem is logged.
pub async fn name_session(
    core: Arc<HaruspexCore>,
    descriptor: BackendDescriptor,
    session_id: String,
    from: String,
    user_id: Option<String>,
) {
    let scope = match core.scopes.get(user_id.as_deref()) {
        Ok(scope) => scope,
        Err(e) => {
            log::warn!("naming a session: opening the user's data failed: {e}");
            return;
        }
    };
    if from.trim().is_empty() || has_title(&scope.db, &session_id) {
        return;
    }
    // Under an id of its own: what goes by the session's is its reply, which a
    // spoken conversation reads out.
    let mut cfg = AgentTurnConfig::new(
        format!("title-{session_id}"),
        format!("title-{}", uuid::Uuid::new_v4()),
        descriptor,
    );
    cfg.thinking_enabled = false;
    cfg.scope = Some(scope.clone());
    cfg.max_iterations = Some(1);
    cfg.max_response_tokens = TITLE_TOKENS.min((cfg.descriptor.context_size / 2).max(1));
    cfg.override_tools = Some(Vec::new());
    cfg.record_only_tools = true;
    let reply = core
        .run_ephemeral(
            cfg,
            SYSTEM_PROMPT,
            user_message(&from),
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await;
    let generated = match reply {
        Ok(r) => clean_title(&r.final_answer),
        Err(e) => {
            log::debug!("[code] naming call for {session_id} failed: {e}");
            String::new()
        }
    };
    let title = if generated.is_empty() {
        title_from_message(&from)
    } else {
        generated
    };
    // Renamed while the call ran: the user's name stays.
    if title.is_empty() || has_title(&scope.db, &session_id) {
        return;
    }
    let patch = CodeSessionMetaPatch {
        title: Some(title.clone()),
        ..Default::default()
    };
    if let Err(e) = scope.db.update_code_session_meta(&session_id, &patch) {
        log::warn!("[code] saving the title of {session_id} failed: {e}");
        return;
    }
    scope
        .events
        .publish(CoreEvent::CodeSessionRenamed { session_id, title });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_cleaned_into_a_title() {
        assert_eq!(clean_title("Fix the login bug"), "Fix the login bug");
        assert_eq!(clean_title("\"Fix the login bug.\""), "Fix the login bug");
        assert_eq!(clean_title("Title: Add dark mode"), "Add dark mode");
        assert_eq!(
            clean_title("session title:  Add dark mode"),
            "Add dark mode"
        );
        assert_eq!(clean_title("Title : Add dark mode"), "Add dark mode");
        assert_eq!(
            clean_title("<think>hmm</think>\n\n**Refactor   the parser**\nmore"),
            "Refactor the parser"
        );
        assert_eq!(clean_title("'Quoted'"), "Quoted");
        assert_eq!(clean_title("<think>only thinking</think>"), "");
        assert_eq!(clean_title(&"word ".repeat(30)).chars().count(), 59);
    }

    #[test]
    fn the_message_is_the_fallback_title() {
        assert_eq!(title_from_message("  fix\nthe   bug  "), "fix the bug");
        let long = "é".repeat(100);
        assert_eq!(title_from_message(&long).chars().count(), TITLE_MAX);
    }

    #[test]
    fn blank_and_slash_titles_are_not_names() {
        assert!(!is_set(""));
        assert!(!is_set("  "));
        assert!(!is_set("/init"));
        assert!(is_set("Fix the bug"));
    }

    #[test]
    fn the_request_shows_at_most_the_start_of_the_message() {
        let long = "x".repeat(5000);
        let msg = user_message(&long);
        assert!(msg.ends_with(&"x".repeat(MESSAGE_MAX)));
        assert!(msg.len() < 2100);
    }
}
