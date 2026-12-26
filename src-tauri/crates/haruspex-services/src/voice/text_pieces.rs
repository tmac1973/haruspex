//! A text for Pocket TTS in pieces that it says whole.
//!
//! It makes up to 50 tokens at a time. It cuts a longer text at its commas,
//! and one without any, such as a command with its symbols as words, it says
//! in one go, leaves words out and reports no error: "rm" was missing in what
//! the user was to approve.

use super::in_words::in_words;

/// Symbols that belong to what comes after them, as [`spellOut`] names them.
///
/// [`spellOut`]: ../../../../../src/lib/audio/conversation/spelledOut.ts
const BEFORE_NAMES: [&str; 13] = [
    "dash",
    "slash",
    "backslash",
    "dot",
    "underscore",
    "colon",
    "equals",
    "at",
    "plus",
    "star",
    "tilde",
    "dollar",
    "space",
];
/// Those that belong to what comes before them too.
const INSIDE_NAMES: [&str; 5] = ["dot", "underscore", "colon", "equals", "at"];

/// Words that begin something new, in prose or in a command.
const BEGINNERS: [&str; 6] = ["and", "but", "or", "space", "pipe", "semicolon"];

/// `text` as Pocket TTS says it right, in pieces that `fits` accepts.
pub fn text_pieces(text: &str, fits: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text = text.trim();
    if !text.contains(char::is_alphanumeric) {
        return Vec::new();
    }
    let said = in_words(text);
    match best_break(text) {
        Some(at) if !fits(&said) => {
            let (head, tail) = text.split_at(at);
            [text_pieces(head, fits), text_pieces(tail, fits)].concat()
        }
        _ => vec![said],
    }
}

/// Where a pause is heard least, and then the nearest to the middle. None for
/// a single letter.
fn best_break(text: &str) -> Option<usize> {
    let middle = text.len() / 2;
    let spaces = text
        .char_indices()
        .filter(|(at, c)| c.is_whitespace() && !text[..*at].ends_with(char::is_whitespace));
    let best = spaces.map(|(at, _)| (rank(&text[..at], &text[at..]), at.abs_diff(middle), at));
    best.min().map(|(.., at)| at).or_else(|| {
        // One long word.
        let letters = text.char_indices().skip(1).map(|(at, _)| at);
        letters.min_by_key(|at| at.abs_diff(middle))
    })
}

fn rank(before: &str, after: &str) -> u8 {
    let last = before.split_whitespace().last().unwrap_or_default();
    let next = after.split_whitespace().next().unwrap_or_default();
    let end = last.trim_end_matches(|c| "\"'”’)]*".contains(c));
    let has_digit = |word: &str| word.contains(|c: char| c.is_ascii_digit());
    if end.ends_with(['.', '!', '?', '…']) {
        return 0;
    }
    let clause = end.ends_with([',', ';', ':', '–', '—']);
    if (has_digit(last) || has_digit(next)) && !clause {
        return 3;
    }
    if BEFORE_NAMES.contains(&last) || INSIDE_NAMES.contains(&next) {
        return 3;
    }
    let begins = clause || (BEGINNERS.contains(&next) && !BEGINNERS.contains(&last));
    // "Well," is no piece of its own.
    let least = (before.len() + after.len()) / 5;
    if begins && before.len().min(after.len()) >= least {
        1
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pieces of up to `most` words.
    fn cut(text: &str, most: usize) -> Vec<String> {
        text_pieces(text, &|t| t.split_whitespace().count() <= most)
    }

    #[test]
    fn a_text_that_fits_stays_whole() {
        assert_eq!(cut(" One, two. Three 4. ", 4), ["One, two. Three four."]);
        assert_eq!(cut("", 4), [""; 0]);
        assert_eq!(cut(" … ", 4), [""; 0]);
    }

    #[test]
    fn a_longer_one_is_cut_at_sentences_then_commas_then_words() {
        assert_eq!(
            cut(
                "One two. Three four five, six. Seven eight nine ten eleven",
                4
            ),
            [
                "One two.",
                "Three four five, six.",
                "Seven eight",
                "nine ten eleven"
            ]
        );
        assert_eq!(
            cut("He said “no way.” Then, at last, he left us all alone.", 5),
            [
                "He said “no way.”",
                "Then, at last,",
                "he left us all alone.",
            ]
        );
    }

    #[test]
    fn numbers_and_names_stay_whole() {
        assert_eq!(
            cut("we paid them about $5 million in the end", 6),
            ["we paid them", "about five million dollars", "in the end"]
        );
        assert_eq!(
            cut("remove slash home slash tim slash a dot txt", 7),
            ["remove slash home", "slash tim", "slash a dot T X T"]
        );
    }

    #[test]
    fn a_command_is_cut_between_what_it_names() {
        let command = "delete slash home slash tim slash music space slash home slash tim slash \
                       letters and and echo done";
        assert_eq!(
            cut(command, 9),
            [
                "delete slash home slash tim slash music",
                "space slash home slash tim slash letters",
                "and and echo done",
            ]
        );
    }

    /// Nothing is lost, and no piece is too long, whatever the text.
    #[test]
    fn all_of_it_is_in_the_pieces() {
        let letters = "x".repeat(50);
        let spelled = "slash home slash tim slash music ".repeat(40);
        for text in [
            "a b c d e f g h i j k l",
            &spelled,
            &"dash ".repeat(99),
            "1 2 3 4 5 6 7",
        ] {
            let cut = cut(text, 5);
            assert!(cut.iter().all(|p| p.split_whitespace().count() <= 5));
            let words: Vec<_> = cut.iter().flat_map(|p| p.split_whitespace()).collect();
            assert_eq!(words.join(" "), in_words(text.trim()));
        }
        let cut = text_pieces(&letters, &|t| t.len() <= 20);
        assert!(cut.iter().all(|p| p.len() <= 20));
        assert_eq!(cut.concat(), letters);
        // What can't be cut comes as it is.
        assert_eq!(text_pieces("a", &|_| false), ["a"]);
        assert_eq!(text_pieces("é ü", &|_| false), ["é", "ü"]);
    }
}
