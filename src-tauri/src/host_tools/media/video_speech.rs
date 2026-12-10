//! The speech tools with no window open: `video_transcribe`,
//! `transcribe_audio`, `video_silences`, `video_captions` and
//! `video_chapters`, as the window's `src/lib/agent/tools/video-transcribe.ts`
//! runs them, with `src/lib/video/words.ts` for word times.
//! [`super::video_look::HeadlessVideo`] decides when they run here.

use haruspex_core::tools::{CancellationToken, ToolDefinition, ToolMeta, ToolOutput};
use serde_json::{json, Value};

use super::video_args::{episode, number, parse_time, text};
use super::video_look::refused;
use super::video_report::{format_duration, format_time};
use crate::video::commands::{self as video, AudioFile, EpisodeClips};
use crate::video::project::VideoSettings;
use crate::video::subtitles::Chapter;
use crate::video::transcribe::Transcript;

/// The tools this module runs.
pub const TOOLS: &[&str] = &[
    "video_transcribe",
    "transcribe_audio",
    "video_silences",
    "video_captions",
    "video_chapters",
];

/// A transcript longer than this is cut, pointing at the rest.
pub const TRANSCRIPT_CAP: usize = 12_000;

/// At most this many words in one answer; past it, the list says where to go on.
pub const WORD_CAP: usize = 600;

/// What a call runs with.
pub struct Run<'a> {
    pub app: &'a tauri::AppHandle,
    pub workdir: &'a str,
    pub settings: VideoSettings,
    pub cancel: &'a CancellationToken,
}

/// Run one of [`TOOLS`].
pub async fn execute(name: &str, args: &Value, run: Run<'_>) -> ToolOutput {
    let done = match name {
        "video_transcribe" => transcribe(args, &run).await,
        "transcribe_audio" => transcribe_audio(args, &run).await,
        "video_silences" => silences(args, &run).await,
        "video_captions" => captions(args, &run),
        "video_chapters" => chapters(args, &run),
        _ => Err(format!("{name} is not run here.")),
    };
    match done {
        Ok(text) => ToolOutput::ok(text),
        Err(e) => refused(&e),
    }
}

/// A name for one transcription, for stopping it.
fn job_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static JOBS: AtomicU64 = AtomicU64::new(0);
    format!(
        "transcribe-headless-{}-{}",
        std::process::id(),
        JOBS.fetch_add(1, Ordering::Relaxed) + 1
    )
}

/// Run a transcription that stops when the turn does.
async fn stoppable<T, F: std::future::Future<Output = T>>(
    cancel: &CancellationToken,
    work: impl FnOnce(String) -> F,
) -> T {
    let job = job_id();
    let stop = {
        let (job, cancel) = (job.clone(), cancel.clone());
        tauri::async_runtime::spawn(async move {
            cancel.cancelled().await;
            video::video_transcribe_cancel(job);
        })
    };
    let out = work(job).await;
    stop.abort();
    out
}

/// No progress line to show with no window: the step's card shows the call.
fn no_progress() -> video::TranscribeProgressFn {
    std::sync::Arc::new(|_| {})
}

async fn transcribe(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let clips: Vec<String> = args
        .get("paths")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let stretch = parse_word_stretch(args.get("words"))?;
    let which = EpisodeClips {
        working_dir: run.workdir.into(),
        episode: episode(args),
        clips,
    };
    let refresh = args.get("refresh").and_then(Value::as_bool) == Some(true);
    let settings = run.settings.clone();
    let transcriber = crate::video::transcriber(run.app);
    let list = stoppable(run.cancel, |job| {
        video::transcribe_episode(&transcriber, which, refresh, settings, job, no_progress())
    })
    .await?;
    Ok(answer(&list, stretch, args))
}

async fn transcribe_audio(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let path =
        text(args, "path").ok_or("transcribe_audio needs \"path\", a sound or video file.")?;
    let stretch = parse_word_stretch(args.get("words"))?;
    let which = AudioFile {
        working_dir: run.workdir.into(),
        path,
        language: text(args, "language"),
    };
    let refresh = args.get("refresh").and_then(Value::as_bool) == Some(true);
    let overrides = run.settings.overrides.clone();
    let transcriber = crate::video::transcriber(run.app);
    let t = stoppable(run.cancel, |job| {
        video::transcribe_file(&transcriber, which, refresh, overrides, job, no_progress())
    })
    .await?;
    Ok(answer(&[t], stretch, args))
}

/// The answer for `list`: the word stretch asked for, else the segment lines.
fn answer(list: &[Transcript], stretch: Option<WordStretch>, args: &Value) -> String {
    match stretch {
        Some(stretch) => words_report(list, stretch, WORD_CAP),
        None => {
            let from = args.get("from").and_then(parse_time).unwrap_or(0.0);
            transcript_report(list, TRANSCRIPT_CAP, from)
        }
    }
}

async fn silences(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let path = text(args, "path").ok_or("video_silences needs \"path\", a clip.")?;
    let min_secs = number(args.get("min_secs")).unwrap_or(1.5);
    let found = video::video_silences(
        run.workdir.into(),
        path.clone(),
        min_secs,
        number(args.get("noise_db")).unwrap_or(-35.0),
        run.settings.clone(),
    )
    .await?;
    if found.is_empty() {
        return Ok(format!("No silences of {min_secs} s or more in {path}."));
    }
    let total: f64 = found.iter().map(|r| r.end - r.start).sum();
    let lines: Vec<String> = found
        .iter()
        .map(|r| {
            format!(
                "{}–{} ({:.1} s)",
                format_duration(r.start),
                format_duration(r.end),
                r.end - r.start
            )
        })
        .collect();
    Ok(format!(
        "{} silences in {path}, {} in all, in the clip's own time:\n{}",
        found.len(),
        format_duration(total),
        lines.join("\n")
    ))
}

fn captions(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let path = video::video_write_captions(
        run.workdir.into(),
        episode(args),
        text(args, "project"),
        text(args, "render"),
    )?;
    Ok(format!(
        "Captions written to {path}. YouTube doesn't get them from Haruspex: the user adds the file in YouTube Studio → Subtitles."
    ))
}

fn chapters(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let list = parse_chapters(args.get("chapters"))?;
    let written = video::video_write_chapters(
        run.workdir.into(),
        episode(args),
        text(args, "project"),
        list,
    )?;
    Ok(format!(
        "Chapters written to {}, for the video's description:\n{}",
        written.path, written.text
    ))
}

/// `chapters: [{title, at}]`, or what is wrong (`parseChapters`).
pub fn parse_chapters(v: Option<&Value>) -> Result<Vec<Chapter>, String> {
    let empty = Vec::new();
    let list = v.and_then(Value::as_array).unwrap_or(&empty);
    let mut out = Vec::new();
    for (n, c) in list.iter().enumerate() {
        let title = text(c, "title");
        let at = c.get("at").and_then(parse_time);
        let (Some(title), Some(at_secs)) = (title, at) else {
            return Err(format!(
                "chapters[{n}] needs \"title\" and \"at\" (a time like 1:23)."
            ));
        };
        out.push(Chapter { title, at_secs });
    }
    if out.is_empty() {
        return Err("video_chapters needs \"chapters\".".into());
    }
    Ok(out)
}

/// The stretch of a clip to list words from, in its own time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WordStretch {
    pub from: f64,
    pub to: f64,
}

/// `{ from, to }` from the tool's argument, `None` when it is not given
/// (`parseWordStretch`).
pub fn parse_word_stretch(v: Option<&Value>) -> Result<Option<WordStretch>, String> {
    let o = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(o @ Value::Object(_)) => o,
        Some(_) => return Err("\"words\" is { \"from\": \"1:02\", \"to\": \"1:30\" }.".into()),
    };
    let from = o.get("from").and_then(parse_time).unwrap_or(0.0);
    let to = match o.get("to") {
        None => Some(f64::INFINITY),
        Some(t) => parse_time(t),
    };
    match to {
        Some(to) if to > from => Ok(Some(WordStretch { from, to })),
        _ => Err("\"words\" needs \"to\" after \"from\", e.g. \"1:02\" to \"1:30\".".into()),
    }
}

/// `1:02.35`: minutes, seconds and hundredths.
pub fn word_time(secs: f64) -> String {
    let hundredths = (secs * 100.0).round().max(0.0) as u64;
    let m = hundredths / 6000;
    let s = (hundredths % 6000) as f64 / 100.0;
    format!("{m}:{s:05.2}")
}

/// Each transcript's words that start inside `stretch`, one a line.
pub fn words_report(list: &[Transcript], stretch: WordStretch, cap: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    for t in list {
        let words: Vec<_> = t.segments.iter().flat_map(|s| s.words.iter()).collect();
        let end = if stretch.to.is_finite() {
            word_time(stretch.to)
        } else {
            "the end".into()
        };
        out.push(format!(
            "{}, words from {} to {end} (start–end, text):",
            t.path,
            word_time(stretch.from)
        ));
        if words.is_empty() {
            out.push("Whisper gave no word times for it.".into());
            out.push(String::new());
            continue;
        }
        let inside: Vec<_> = words
            .iter()
            .filter(|w| w.start >= stretch.from - 0.005 && w.start < stretch.to)
            .collect();
        for w in &inside {
            if n == cap {
                out.push(format!(
                    "… (stopped at {cap} words; ask again with words.from \"{}\")",
                    word_time(w.start)
                ));
                return out.join("\n").trim().to_string();
            }
            out.push(format!(
                "{}–{} {}",
                word_time(w.start),
                word_time(w.end),
                w.text
            ));
            n += 1;
        }
        if inside.is_empty() {
            out.push("No words in that stretch.".into());
        }
        out.push(String::new());
    }
    out.join("\n").trim().to_string()
}

/// Characters as the window counts them (UTF-16), so a cut falls where its does.
fn length(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Each clip's speech from `from` (s, in its own time), as long as it fits
/// in `cap` (`transcriptReport`).
pub fn transcript_report(list: &[Transcript], cap: usize, from: f64) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut used = 0;
    let mut cut: Option<(String, f64)> = None;
    for t in list {
        let language = t
            .language
            .as_deref()
            .filter(|l| !l.is_empty())
            .map(|l| format!(", {l}"))
            .unwrap_or_default();
        let since = if from > 0.0 {
            format!(", from {}", format_time(from))
        } else {
            String::new()
        };
        let head = format!(
            "{} ({}{language}{since}):",
            t.path,
            format_duration(t.duration_secs)
        );
        used += length(&head);
        parts.push(head);
        for s in &t.segments {
            if s.start < from - 0.05 {
                continue;
            }
            let line = format!("[{}] {}", format_duration(s.start), s.text);
            if used + length(&line) > cap {
                cut = Some((t.path.clone(), s.start));
                break;
            }
            used += length(&line) + 1;
            parts.push(line);
        }
        if cut.is_some() {
            break;
        }
        parts.push(String::new());
    }
    if let Some((path, at)) = cut {
        // Name where the rest starts and how to read it, so a long clip can be read to its end.
        let at = format_time(at);
        let quoted = serde_json::to_string(&path).unwrap_or_default();
        parts.push(format!(
            "… (cut here to fit; {path} goes on at {at}: ask again with paths: [{quoted}] and from: \"{at}\")"
        ));
    }
    if list.iter().any(|t| t.model == "ggml-base.en.bin") {
        parts.push(
            "Transcribed with base.en; Settings → Video editing can download a more accurate model, then transcribe again with refresh."
                .into(),
        );
    }
    parts.join("\n").trim().to_string()
}

fn tool(name: &str, description: &str, parameters: Value) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: "video".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        },
    )
}

fn words_param() -> Value {
    json!({
        "type": "object",
        "description": "List each word with its start and end instead, for this stretch (e.g. { \"from\": \"0:40\", \"to\": \"0:50\" }), to cut on a word.",
        "properties": {
            "from": { "type": "string", "description": "In the clip’s own time, e.g. \"0:40\"." },
            "to": { "type": "string", "description": "Default: the end." }
        }
    })
}

fn episode_param() -> Value {
    json!({
        "type": "string",
        "description": "The episode folder, relative to the working folder (e.g. \"ep012\"). Empty when the working folder is the episode."
    })
}

fn project_param() -> Value {
    json!({
        "type": "string",
        "description": "The project file (.mlt or .kdenlive), relative to the working folder. Omit for the episode’s project."
    })
}

fn refresh_param() -> Value {
    json!({
        "type": "boolean",
        "description": "Transcribe again with the best model even if a transcript is kept."
    })
}

/// The window's schemas for the five tools.
pub fn definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        tool(
            "video_transcribe",
            "Transcribe an episode's clips with timestamps in each clip's own time. Takes a while for long footage; kept, so asking again is instant until a clip changes.",
            json!({
                "type": "object",
                "properties": {
                    "episode": episode_param(),
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Just these clips. Default: every clip in the episode with sound."
                    },
                    "refresh": refresh_param(),
                    "from": {
                        "type": "string",
                        "description": "Start each clip's transcript here, in its own time (e.g. \"13:01.6\"), to read on where a long one was cut."
                    },
                    "words": words_param()
                }
            }),
        ),
        tool(
            "transcribe_audio",
            "Transcribe any sound or video file in the working folder, with timestamps. Kept, so asking again is instant until the file changes.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The file, relative to the working folder." },
                    "language": {
                        "type": "string",
                        "description": "A language code such as \"en\" or \"de\". Default: detected (English only until Settings → Video editing has the larger model)."
                    },
                    "refresh": refresh_param(),
                    "words": words_param()
                },
                "required": ["path"]
            }),
        ),
        tool(
            "video_silences",
            "List the quiet stretches in a clip, in its own time. To cut them, use video_edit's remove_silences.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The clip, relative to the working folder." },
                    "min_secs": { "type": "number", "description": "Shortest silence to list. Default 1.5." },
                    "noise_db": {
                        "type": "number",
                        "description": "Quieter than this counts as silence. Default -35."
                    }
                },
                "required": ["path"]
            }),
        ),
        tool(
            "video_captions",
            "Write an SRT caption file for the cut from its clips’ transcripts, next to the newest render (or the one named).",
            json!({
                "type": "object",
                "properties": {
                    "episode": episode_param(),
                    "project": project_param(),
                    "render": {
                        "type": "string",
                        "description": "A render to put it beside, relative to the working folder."
                    }
                }
            }),
        ),
        tool(
            "video_chapters",
            "Check YouTube chapters for the cut and save them for the description. Take each time from the start of the chapter's first line in video_project_read with transcript: true, which is in the video's time. YouTube needs the first at 0:00, at least 3, each 10 s or longer.",
            json!({
                "type": "object",
                "properties": {
                    "episode": episode_param(),
                    "project": project_param(),
                    "chapters": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "at": {
                                    "type": "string",
                                    "description": "Where it starts in the video, e.g. \"0:00\", \"4:35\"."
                                }
                            },
                            "required": ["title", "at"]
                        }
                    }
                },
                "required": ["chapters"]
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    //! The window's cases, from `video-transcribe.test.ts` and `words.test.ts`.
    use super::*;
    use crate::whisper::{Segment, Word};

    fn word(start: f64, end: f64, text: &str) -> Word {
        Word {
            start,
            end,
            text: text.into(),
        }
    }

    fn segment(start: f64, end: f64, text: &str, words: Vec<Word>) -> Segment {
        Segment {
            start,
            end,
            text: text.into(),
            words,
        }
    }

    fn transcript() -> Transcript {
        Transcript {
            path: "ep010/raw/obs.mp4".into(),
            model: "ggml-large-v3-turbo.bin".into(),
            language: Some("en".into()),
            duration_secs: 1943.0,
            segments: vec![
                segment(0.0, 8.9, "So I have set up image generation.", vec![]),
                segment(
                    65.2,
                    70.0,
                    "Um, let me start again.",
                    vec![
                        word(65.2, 65.5, "Um,"),
                        word(65.9, 66.1, "let"),
                        word(66.1, 66.3, "me"),
                        word(66.3, 66.8, "start"),
                        word(66.8, 67.4, "again."),
                    ],
                ),
            ],
        }
    }

    #[test]
    fn the_transcript_is_stamped_in_the_clip_s_time() {
        let text = transcript_report(&[transcript()], TRANSCRIPT_CAP, 0.0);
        assert!(text.contains("ep010/raw/obs.mp4 (32:23, en):"));
        assert!(text.contains("[1:05] Um, let me start again."));
        assert!(!text.contains("base.en"));
        let base = Transcript {
            model: "ggml-base.en.bin".into(),
            ..transcript()
        };
        assert!(
            transcript_report(&[base], TRANSCRIPT_CAP, 0.0).contains("Settings → Video editing")
        );
    }

    #[test]
    fn a_long_transcript_is_cut_and_says_how_to_get_the_rest() {
        let long = Transcript {
            segments: (0..2000)
                .map(|i| segment(i as f64, i as f64 + 1.0, &"words ".repeat(5), vec![]))
                .collect(),
            ..transcript()
        };
        let text = transcript_report(std::slice::from_ref(&long), 2000, 0.0);
        assert!(text.chars().count() < 2400);
        let at = text
            .split("goes on at ")
            .nth(1)
            .and_then(|s| s.split(": ask").next())
            .unwrap()
            .to_string();
        assert!(text.contains(&format!(
            "ask again with paths: [\"ep010/raw/obs.mp4\"] and from: \"{at}\""
        )));
        let from = parse_time(&json!(at)).unwrap();
        let rest = transcript_report(&[long], 2000, from);
        assert!(rest.contains(&format!("ep010/raw/obs.mp4 (32:23, en, from {at}):")));
        assert!(rest.contains(&format!("[{}] words", format_duration(from))));
        assert!(!rest.contains("[0:00]"));
    }

    #[test]
    fn chapters_are_read_and_what_is_missing_is_named() {
        let list = parse_chapters(Some(
            &json!([{"title": " Intro ", "at": "0:00"}, {"title": "Build", "at": "4:35"}]),
        ))
        .unwrap();
        assert_eq!(list[0].title, "Intro");
        assert_eq!(list[1].at_secs, 275.0);
        assert_eq!(
            parse_chapters(Some(
                &json!([{"title": "A", "at": 0}, {"title": "", "at": 5}])
            ))
            .unwrap_err(),
            "chapters[1] needs \"title\" and \"at\" (a time like 1:23)."
        );
        assert_eq!(
            parse_chapters(None).unwrap_err(),
            "video_chapters needs \"chapters\"."
        );
    }

    #[test]
    fn word_times_are_written_to_a_hundredth() {
        assert_eq!(word_time(0.0), "0:00.00");
        assert_eq!(word_time(65.237), "1:05.24");
        assert_eq!(word_time(3725.5), "62:05.50");
    }

    #[test]
    fn a_word_stretch_defaults_to_the_whole_clip() {
        assert_eq!(parse_word_stretch(None), Ok(None));
        assert_eq!(
            parse_word_stretch(Some(&json!({}))),
            Ok(Some(WordStretch {
                from: 0.0,
                to: f64::INFINITY
            }))
        );
        assert_eq!(
            parse_word_stretch(Some(&json!({"from": "0:40", "to": 50}))),
            Ok(Some(WordStretch {
                from: 40.0,
                to: 50.0
            }))
        );
        assert!(
            parse_word_stretch(Some(&json!({"from": "0:40", "to": "0:10"})))
                .unwrap_err()
                .contains("after \"from\"")
        );
        assert!(parse_word_stretch(Some(&json!("0:40")))
            .unwrap_err()
            .contains("\"words\" is"));
    }

    #[test]
    fn words_stop_at_the_cap_and_say_where_to_go_on() {
        let words = (0..10)
            .map(|i| word(i as f64, i as f64 + 0.5, &format!("w{i}")))
            .collect();
        let t = Transcript {
            path: "vo.wav".into(),
            segments: vec![segment(0.0, 60.0, "", words)],
            ..transcript()
        };
        let all = WordStretch {
            from: 0.0,
            to: f64::INFINITY,
        };
        let text = words_report(std::slice::from_ref(&t), all, 3);
        assert_eq!(text.lines().count(), 5);
        assert!(text.contains("0:02.00–0:02.50 w2"));
        assert!(text.contains("ask again with words.from \"0:03.00\""));
        let none = Transcript {
            segments: vec![segment(0.0, 60.0, "", vec![])],
            ..t
        };
        let ten = WordStretch {
            from: 0.0,
            to: 10.0,
        };
        assert!(words_report(&[none], ten, WORD_CAP).contains("no word times"));
        let stretch = WordStretch {
            from: 66.0,
            to: 66.5,
        };
        let some = words_report(&[transcript()], stretch, WORD_CAP);
        assert!(some.contains(" me") && some.contains(" start") && !some.contains(" let"));
    }
}
