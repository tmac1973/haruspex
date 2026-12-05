//! The prompt for a clip that continues another from its last second.
//!
//! The server holds the source's last second, picture and sound, and the
//! model plans the whole new clip from its prompt, held second included. So a
//! spoken line in that prompt has to start with exactly the words said in the
//! held second: quote fewer and the speech starts mid-sentence, quote more and
//! the words are said twice (llama-toolchest's "Continue prompts" guide).
//!
//! A section's prompt is used for each of its clips, and its quoted words
//! belong to its first clip. A continuation drops them and says what the held
//! second has instead, from `HeldSpeech`: known words, silence, or unknown.
//! Today that is a guess from the source's prompt and sound (`guess_held`).
//!
//! Ports `src/lib/sequence/spec/continuePrompt.ts`.

use std::sync::LazyLock;

use regex::Regex;

use crate::job_video::HeldSpeech;
use crate::jobs::specs::assets::js_trim;

/// A quoted span: straight or curly double quotes.
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["“][^"”]*["”]"#).unwrap());
/// A quote that ends a sentence.
static ENDS_SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[.!?…]["”]$"#).unwrap());
/// Where a sentence splits into clauses.
static CLAUSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[,;:]\s*").unwrap());
/// Marks a quoted span while sentences are split.
const MARK: char = '\u{0}';

/// Words that put speech in a scene. LTX makes someone talk from "after
/// speaking, he walks on" as readily as from a quote (live run, #1173).
static SPEAKING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?-u:\b)(say|says|said|saying|speak|speaks|speaking|spoke|talk|talks|talking|tell|tells|telling|ask|asks|asking|whisper|whispers|whispering|shout|shouts|shouting|reply|replies|replying|mutter|mutters|muttering|voice|line|words)(?-u:\b)",
    )
    .unwrap()
});

/// What the clip sounds like once no one talks, said as what is heard: a
/// prompt that only says "no more words" still gets a mumble.
const QUIET: &str = "Nobody talks; the only sound is the place itself.";

/// The prompt quotes something (`hasQuotedSpeech`).
pub fn has_quoted_speech(prompt: &str) -> bool {
    QUOTED.is_match(prompt)
}

/// `prompt` without what quotes speech or speaks of it (`withoutSpeech`):
/// each clause that does is dropped, so "He walks on, saying: …" keeps "He
/// walks on."
pub fn without_speech(prompt: &str) -> String {
    // A quote that ends a sentence ends the sentence it is in.
    let masked = QUOTED.replace_all(prompt, |c: &regex::Captures| {
        if ENDS_SENTENCE.is_match(&c[0]) {
            format!("{MARK}.")
        } else {
            MARK.to_string()
        }
    });
    sentences(&masked)
        .into_iter()
        .map(clean)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` split at the whitespace after each `.`, `!` or `?`
/// (`split(/(?<=[.!?])\s+/)`).
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c.is_whitespace() && matches!(prev, Some('.' | '!' | '?')) {
            out.push(&text[start..i]);
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if !d.is_whitespace() {
                    break;
                }
                end = j + d.len_utf8();
                chars.next();
            }
            start = end;
            prev = None;
            continue;
        }
        prev = Some(c);
    }
    out.push(&text[start..]);
    out
}

/// One sentence without its speaking clauses, or `""` when none is left
/// (`clean`).
fn clean(sentence: &str) -> String {
    let body = js_trim(sentence).trim_end_matches(['.', '!', '?']);
    let kept: Vec<&str> = CLAUSE
        .split(body)
        .filter(|c| !c.is_empty() && !c.contains(MARK) && !SPEAKING.is_match(c))
        .collect();
    if kept.is_empty() {
        return String::new();
    }
    format!("{}.", upper_first(&kept.join(", ")))
}

fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What a continuation leaves out, with the section's own negative prompt
/// (`continuationNegative`).
pub fn continuation_negative(prompt: &str, negative: Option<&str>) -> Option<String> {
    if !has_quoted_speech(prompt) {
        return negative.map(str::to_string);
    }
    let parts: Vec<&str> = [
        negative.map(js_trim),
        Some("talking, speech, voices, mumbling"),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !p.is_empty())
    .collect();
    Some(parts.join(", "))
}

/// What the held second of a source clip most likely says, without hearing
/// it (`guessHeld`): a clip with no sound, or one whose prompt quotes no
/// speech, ends in silence.
pub fn guess_held(prompt: &str, has_audio: bool) -> HeldSpeech {
    if !has_audio || !has_quoted_speech(prompt) {
        HeldSpeech::Silent
    } else {
        HeldSpeech::Unknown
    }
}

/// The prompt for a clip continuing one whose held second has `held`
/// (`continuationPrompt`).
pub fn continuation_prompt(prompt: &str, held: &HeldSpeech) -> String {
    let quoted = has_quoted_speech(prompt);
    let scene = if quoted {
        without_speech(prompt)
    } else {
        js_trim(prompt).to_string()
    };
    let mut parts = vec!["The shot carries on without a cut.".to_string(), scene];
    match held {
        HeldSpeech::Words { text } if !js_trim(text).is_empty() => {
            let words = js_trim(text)
                .trim_start_matches(|c: char| c == '.' || c == '…' || c.is_whitespace());
            parts.push(format!(
                "The speaker finishes the line: \"…{words}\" Then {}",
                lower_first(QUIET)
            ));
        }
        HeldSpeech::Unknown => parts.push(format!(
            "The speaker finishes the sentence already under way. Then {}",
            lower_first(QUIET)
        )),
        _ if quoted => parts.push(QUIET.to_string()),
        _ => {}
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAYS: &str = "A man in a yellow jacket walks along a park path. He says: \"I left the keys near the fountain.\" The camera is static.";

    #[test]
    fn drops_the_sentences_that_quote_speech_and_keeps_the_rest() {
        assert_eq!(
            without_speech(SAYS),
            "A man in a yellow jacket walks along a park path. The camera is static."
        );
        assert_eq!(
            without_speech("She whispers “come here” softly. A dog barks."),
            "A dog barks."
        );
        assert_eq!(
            without_speech("He says: \"Hi!\" Then he leaves."),
            "Then he leaves."
        );
        assert_eq!(
            without_speech("A fox walks in snow."),
            "A fox walks in snow."
        );
    }

    #[test]
    fn keeps_what_a_speaking_sentence_shows_and_drops_what_speaks_of_speech() {
        // The spec of the live run on #1173, whose continuation mumbled.
        assert_eq!(
            without_speech(
                "A man walks along a park path, turning his head as he says, \"I left the keys by the fountain.\" After speaking, he keeps walking down the path in a static wide shot."
            ),
            "A man walks along a park path. He keeps walking down the path in a static wide shot."
        );
    }

    #[test]
    fn calls_a_silent_clip_or_one_whose_prompt_quotes_nothing_silent() {
        assert_eq!(guess_held(SAYS, false), HeldSpeech::Silent);
        assert_eq!(guess_held("A fox walks.", true), HeldSpeech::Silent);
        assert_eq!(guess_held(SAYS, true), HeldSpeech::Unknown);
    }

    #[test]
    fn carries_the_scene_on_without_saying_the_sections_line_again() {
        let p = continuation_prompt(SAYS, &HeldSpeech::Silent);
        assert!(p.starts_with("The shot carries on without a cut."));
        assert!(!has_quoted_speech(&p));
        assert!(p.contains("walks along a park path"));
        assert!(p.ends_with("Nobody talks; the only sound is the place itself."));
    }

    #[test]
    fn starts_the_line_with_exactly_the_held_words_when_they_are_known() {
        let p = continuation_prompt(
            SAYS,
            &HeldSpeech::Words {
                text: "…near the fountain.".into(),
            },
        );
        assert!(p.contains(
            "The speaker finishes the line: \"…near the fountain.\" Then nobody talks; the only sound is the place itself."
        ));
        assert!(!p.contains("I left the keys"));
    }

    #[test]
    fn finishes_the_sentence_without_quoting_it_when_the_held_words_are_unknown() {
        let p = continuation_prompt(SAYS, &HeldSpeech::Unknown);
        assert!(p.contains("finishes the sentence already under way"));
        assert!(!has_quoted_speech(&p));
    }

    #[test]
    fn leaves_speech_out_of_the_negative_prompt_only_where_the_section_speaks() {
        assert_eq!(
            continuation_negative(SAYS, Some("blurry")).as_deref(),
            Some("blurry, talking, speech, voices, mumbling")
        );
        assert_eq!(
            continuation_negative(SAYS, None).as_deref(),
            Some("talking, speech, voices, mumbling")
        );
        assert_eq!(
            continuation_negative("A fox walks.", Some("blurry")).as_deref(),
            Some("blurry")
        );
        assert_eq!(continuation_negative("A fox walks.", None), None);
    }

    #[test]
    fn says_nothing_about_speech_for_a_scene_without_any() {
        assert_eq!(
            continuation_prompt("A fox walks in snow.", &HeldSpeech::Silent),
            "The shot carries on without a cut. A fox walks in snow."
        );
    }
}
