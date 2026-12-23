//! Captions (SRT) and YouTube chapters from the cut's transcript.

use super::timeline::Line;
use serde::{Deserialize, Serialize};

/// Characters per caption line, and lines per caption.
const LINE_CHARS: usize = 42;
const MAX_LINES: usize = 2;
/// The longest a caption stays up.
const MAX_CUE_SECS: f64 = 7.0;

/// `00:01:02,500`.
fn srt_time(secs: f64) -> String {
    let ms = (secs.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// A stretch of text a caption line isn't broken inside.
#[derive(Clone, Debug, PartialEq)]
struct Word {
    text: String,
    chars: usize,
    /// Whether a space comes before it, unless it starts a line.
    spaced: bool,
}

/// Whether `c` is Japanese or Chinese, which put no spaces between words, so
/// a line may break after any character.
fn is_unspaced(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{312f}' | '\u{31a0}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}

/// Marks and small kana that don't start a line.
fn stays_behind(c: char) -> bool {
    ".,:;!?)%、。，．・：；？！゛゜ヽヾゝゞ々ー」』）］｝〉》】〕～…ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ"
        .contains(c)
}

/// The text's words. One too long for a line is broken at the line's length.
fn words(text: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    for run in text.split_whitespace() {
        let mut spaced = true;
        let mut before: Option<char> = None;
        for c in run.chars() {
            let joins =
                before.is_some_and(|b| stays_behind(c) || (!is_unspaced(b) && !is_unspaced(c)));
            match out.last_mut() {
                Some(w) if joins && w.chars < LINE_CHARS => {
                    w.text.push(c);
                    w.chars += 1;
                }
                _ => out.push(Word {
                    text: c.into(),
                    chars: 1,
                    spaced,
                }),
            }
            spaced = false;
            before = Some(c);
        }
    }
    out
}

/// Words into lines of at most `LINE_CHARS`.
fn wrap(words: &[Word]) -> Vec<String> {
    let mut lines: Vec<(String, usize)> = Vec::new();
    for w in words {
        let space = usize::from(w.spaced);
        match lines.last_mut() {
            Some((l, n)) if *n + space + w.chars <= LINE_CHARS => {
                if w.spaced {
                    l.push(' ');
                }
                l.push_str(&w.text);
                *n += space + w.chars;
            }
            _ => lines.push((w.text.clone(), w.chars)),
        }
    }
    lines.into_iter().map(|(l, _)| l).collect()
}

/// How much is said in `words`, to share time by.
fn weight(words: &[Word]) -> usize {
    words.iter().map(|w| w.chars).sum()
}

/// `words` in `n` parts of about the same weight, none of them empty; `n` is
/// at most the number of words.
fn parts(words: &[Word], n: usize) -> Vec<&[Word]> {
    let mut out = Vec::with_capacity(n);
    let mut rest = words;
    for left in (2..=n).rev() {
        let share = weight(rest) as f64 / left as f64;
        let mut take = 1;
        while take < rest.len() - (left - 1)
            && weight(&rest[..take]) as f64 + rest[take].chars as f64 / 2.0 <= share
        {
            take += 1;
        }
        let (part, after) = rest.split_at(take);
        out.push(part);
        rest = after;
    }
    out.push(rest);
    out
}

/// One line of speech as one or more captions: at most two lines of text and
/// seven seconds each, the time shared out by how much each says. A single
/// word said for longer goes after seven seconds.
fn cues(line: &Line) -> Vec<(f64, f64, String)> {
    let words = words(&line.text);
    if words.is_empty() {
        return Vec::new();
    }
    let duration = (line.end - line.start).max(0.0);
    let secs = |part: &[Word]| duration * weight(part) as f64 / weight(&words) as f64;
    let fits = |part: &&[Word]| wrap(part).len() <= MAX_LINES && secs(part) <= MAX_CUE_SECS + 1e-9;
    let by_text = wrap(&words).len().div_ceil(MAX_LINES);
    let by_time = (duration / MAX_CUE_SECS).ceil() as usize;
    let fewest = by_text.max(by_time).clamp(1, words.len());
    let chunks = (fewest..words.len())
        .map(|n| parts(&words, n))
        .find(|p| p.iter().all(fits))
        .unwrap_or_else(|| parts(&words, words.len()));
    let mut at = line.start;
    chunks
        .into_iter()
        .map(|part| {
            let span = secs(part);
            let cue = (at, at + span.min(MAX_CUE_SECS), wrap(part).join("\n"));
            at += span;
            cue
        })
        .collect()
}

/// The SRT for the cut's speech.
pub fn srt(lines: &[Line]) -> String {
    let mut out = String::new();
    let mut n = 0;
    for line in lines {
        for (start, end, text) in cues(line) {
            n += 1;
            out.push_str(&format!(
                "{n}\n{} --> {}\n{text}\n\n",
                srt_time(start),
                srt_time(end)
            ));
        }
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub title: String,
    /// Seconds into the video.
    pub at_secs: f64,
}

/// `1:23`, or `1:02:03` past an hour, as YouTube reads chapter times.
pub fn chapter_time(secs: f64) -> String {
    let t = secs.max(0.0).floor() as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}

/// YouTube's rules for chapters: the first at 0:00, at least three, each at
/// least ten seconds long, in order. Every problem, for the model to fix.
pub fn check_chapters(chapters: &[Chapter], total_secs: f64) -> Vec<String> {
    let mut problems = Vec::new();
    if chapters.len() < 3 {
        problems.push("YouTube needs at least 3 chapters.".into());
    }
    if chapters.first().is_some_and(|c| c.at_secs.floor() != 0.0) {
        problems.push("The first chapter must start at 0:00.".into());
    }
    for (i, c) in chapters.iter().enumerate() {
        if c.title.trim().is_empty() {
            problems.push(format!("Chapter {} has no title.", i + 1));
        }
        let next = chapters.get(i + 1).map_or(total_secs, |n| n.at_secs);
        if next <= c.at_secs {
            problems.push(format!("Chapter {} is not before the one after it.", i + 1));
        } else if next - c.at_secs < 10.0 {
            problems.push(format!(
                "Chapter {} ({} {}) is shorter than 10 seconds.",
                i + 1,
                chapter_time(c.at_secs),
                c.title.trim()
            ));
        }
    }
    problems
}

/// The text block for a video's description.
pub fn chapters_text(chapters: &[Chapter]) -> String {
    chapters
        .iter()
        .map(|c| format!("{} {}", chapter_time(c.at_secs), c.title.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64, text: &str) -> Line {
        Line {
            start,
            end,
            text: text.into(),
            index: 1,
            audio: false,
            words: vec![],
        }
    }

    #[test]
    fn short_lines_are_one_cue() {
        let s = srt(&[line(1.0, 2.5, "Hello and welcome.")]);
        assert_eq!(
            s,
            "1\n00:00:01,000 --> 00:00:02,500\nHello and welcome.\n\n"
        );
    }

    #[test]
    fn long_or_slow_speech_is_split_and_wrapped() {
        let words = "word ".repeat(40);
        let c = cues(&line(0.0, 20.0, &words));
        assert!(c.len() >= 3, "{c:?}");
        for (start, end, text) in &c {
            assert!(end - start <= MAX_CUE_SECS + 1e-9);
            assert!(text.lines().count() <= MAX_LINES);
            assert!(text.lines().all(|l| l.len() <= LINE_CHARS));
        }
        assert!((c.last().unwrap().1 - 20.0).abs() < 1e-9);
    }

    /// The captions' text put back together, after checking their limits.
    fn within_limits(end: f64, text: &str) -> String {
        let c = cues(&line(0.0, end, text));
        for (start, end, text) in &c {
            assert!(end - start <= MAX_CUE_SECS + 1e-9, "{c:?}");
            assert!(text.lines().count() <= MAX_LINES, "{c:?}");
            assert!(
                text.lines().all(|l| l.chars().count() <= LINE_CHARS),
                "{c:?}"
            );
        }
        assert!(c.windows(2).all(|w| w[0].1 <= w[1].0 + 1e-9), "{c:?}");
        c.iter()
            .map(|(_, _, t)| t.replace('\n', " "))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn uneven_words_keep_the_limits() {
        let long_first = "Internationalization considerations notwithstanding, administrators \
                          misunderstand configuration documentation so we go on to the end of it";
        assert_eq!(within_limits(6.0, long_first), long_first);
        let slow = "That is how it works.";
        assert_eq!(within_limits(13.0, slow), slow);
        // Two captions would be enough, but not for any two words together.
        let three = "Right, exactly, right.";
        assert_eq!(within_limits(13.0, three), three);
        assert_eq!(cues(&line(0.0, 13.0, three)).len(), 3);
        // One word can't be split: it goes when its time is up.
        assert_eq!(within_limits(20.0, "Aaah."), "Aaah.");
        let address = format!("See https://example.com/{} for it.", "path/".repeat(20));
        assert_eq!(
            within_limits(5.0, &address).replace(' ', ""),
            address.replace(' ', "")
        );
    }

    #[test]
    fn text_without_spaces_keeps_the_limits() {
        let text = "今日は動画編集の方法を説明します。".repeat(5);
        assert_eq!(within_limits(12.0, &text).replace(' ', ""), text);
        for (_, _, cue) in cues(&line(0.0, 12.0, &text)) {
            assert!(cue.lines().all(|l| !l.starts_with('。')), "{cue}");
        }
        // Words in another script keep their spaces and aren't broken.
        assert_eq!(
            within_limits(3.0, "これはOpen Sourceです。"),
            "これはOpen Sourceです。"
        );
    }

    #[test]
    fn a_line_counts_characters_not_bytes() {
        let c = cues(&line(0.0, 3.0, "Сегодня мы откроем этот новый проект"));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].2.lines().count(), 1, "36 characters fit one line");
    }

    #[test]
    fn srt_times_format() {
        assert_eq!(srt_time(3723.4567), "01:02:03,457");
    }

    #[test]
    fn chapters_follow_youtubes_rules() {
        let ok = [
            Chapter {
                title: "Intro".into(),
                at_secs: 0.0,
            },
            Chapter {
                title: "Building".into(),
                at_secs: 65.0,
            },
            Chapter {
                title: "Outro".into(),
                at_secs: 3700.0,
            },
        ];
        assert!(check_chapters(&ok, 3800.0).is_empty());
        assert_eq!(
            chapters_text(&ok),
            "0:00 Intro\n1:05 Building\n1:01:40 Outro"
        );
        let bad = [
            Chapter {
                title: "Intro".into(),
                at_secs: 3.0,
            },
            Chapter {
                title: "Too soon".into(),
                at_secs: 8.0,
            },
        ];
        let p = check_chapters(&bad, 100.0);
        assert!(p.iter().any(|x| x.contains("at least 3")));
        assert!(p.iter().any(|x| x.contains("0:00")));
        assert!(p.iter().any(|x| x.contains("shorter than 10")));
    }
}
