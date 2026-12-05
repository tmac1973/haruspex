//! The Video sequence job's prompts. Each turn does one thing: the interview
//! asks, the spec turn writes the spec through one forced call, the check
//! turn answers two questions about a seam.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/prompts.ts`, word for word.

use serde_json::Value;

use super::estimate::RunEstimate;
use super::plan::{ClipPlan, PlanItem};
use super::spec::{Join, JoinKind, Section, SequenceSpec, SpeakingSection};
use super::tools::SUBMIT_SEQUENCE_SPEC_TOOL;
use crate::jobs::specs::assets::js_number_string;

pub const INTERVIEW_DONE: &str = "INTERVIEW DONE";

/// A count and its noun, plural unless one.
fn plural(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

/// A number as JavaScript writes it in a template string.
pub(super) fn num(x: f64) -> String {
    js_number_string(x)
}

/// Whole floats as integers, so JSON shows `60`, not `60.0`, as
/// `JSON.stringify` does.
fn js_numbers(v: Value) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 9.0e15 => Value::from(f as i64),
            _ => Value::Number(n),
        },
        Value::Array(items) => Value::Array(items.into_iter().map(js_numbers).collect()),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, js_numbers(v))).collect())
        }
        other => other,
    }
}

/// `JSON.stringify(v, null, 2)`. Keys come in serde's order: a struct's
/// field order, or sorted for a map.
pub(super) fn pretty_json(v: &Value) -> String {
    serde_json::to_string_pretty(&js_numbers(v.clone())).unwrap_or_default()
}

/// The interview turn's prompt (`interviewPrompt`).
pub fn interview_prompt(brief: &str, context: &str) -> String {
    [
        "You are planning one long generated video with the user. They gave this brief:",
        "",
        brief,
        "",
        "What the run has to work with:",
        "",
        context,
        "",
        "Ask the user, ONE question at a time, only what the brief leaves open. The things a spec needs:",
        "- how long each section is (and so the whole video);",
        "- how each section joins the next: a hard cut, a crossfade, or a generated transition;",
        "- the sound: the clips’ own sound, music (and its style for which sections), narration (its words);",
        "- start pictures from the episode folder, if any;",
        "- existing clips from the episode folder to mix in, and where.",
        "",
        "The ONLY way to ask is to CALL the `ask_user_question` tool, with a `question` and 2–4 `options`, your recommended one first. Never ask in prose.",
        "Skip anything the brief already settles. If the user answers \"proceed\", stop asking.",
        &format!(
            "When nothing is left open, write a short list of what was decided and end with the line {INTERVIEW_DONE}."
        ),
    ]
    .join("\n")
}

/// The spec turn's prompt (`specPrompt`). `answers` is what the interview
/// decided; empty when there was none.
pub fn spec_prompt(brief: &str, answers: &str, context: &str) -> String {
    let lines = [
        "Write the spec for one long generated video.".to_string(),
        String::new(),
        format!("The brief:\n{brief}"),
        if answers.is_empty() {
            String::new()
        } else {
            format!("\nWhat the user decided:\n{answers}")
        },
        String::new(),
        format!("What the run has to work with:\n\n{context}"),
        String::new(),
        "Rules:".to_string(),
        "- Sections in order. A generated section has an id (a short lowercase slug), a prompt and its seconds. An existing section has an id and a path from the list above.".to_string(),
        "- `style` is one line every clip shares: the subject, the look, the light. Do not repeat it in each prompt.".to_string(),
        "- A speaking section does not get `style`: its prompt and portrait_prompt say the person, the place and the look.".to_string(),
        "- A prompt says what happens in that section: the subject, the action, the camera. Keep it to one or two sentences.".to_string(),
        "- One join between each two sections.".to_string(),
        "- Use only paths from the lists above. Do not make up files.".to_string(),
        "- Only what the brief and the user asked for: no extra sections, no music or narration nobody asked for.".to_string(),
        String::new(),
        format!("Call {SUBMIT_SEQUENCE_SPEC_TOOL} once with the whole spec."),
    ];
    // The TS drops every empty line, the blank separators with them.
    lines
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The spec turn's retry, with the problems quoted (`specRetryPrompt`).
/// `previous` is the last submission's arguments, when there were any.
pub fn spec_retry_prompt(problems: &[String], previous: Option<&Value>) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(prev) = previous.filter(|p| !is_falsy(p)) {
        lines.extend([
            "Your last spec:".to_string(),
            "```json".to_string(),
            pretty_json(prev),
            "```".to_string(),
            String::new(),
        ]);
    }
    lines.push(
        "It could not be used. Fix exactly these, keep everything else, and submit the whole spec again:"
            .to_string(),
    );
    lines.extend(problems.iter().map(|p| format!("- {p}")));
    lines.push(String::new());
    lines.push(format!("Call {SUBMIT_SEQUENCE_SPEC_TOOL}."));
    lines.join("\n")
}

/// JavaScript's falsy, for a JSON value.
fn is_falsy(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f == 0.0),
        Value::String(s) => s.is_empty(),
        _ => false,
    }
}

/// The user's change to a spec, as the revise turn's message
/// (`reviseUserMessage`).
pub fn revise_user_message(spec: &SequenceSpec, change: &str) -> String {
    let json = serde_json::to_value(spec).unwrap_or(Value::Null);
    [
        "Here is the current spec:".to_string(),
        "```json".to_string(),
        pretty_json(&json),
        "```".to_string(),
        String::new(),
        format!("The user wants this changed: {change}"),
        String::new(),
        format!("Change only that, and call {SUBMIT_SEQUENCE_SPEC_TOOL} with the whole spec."),
    ]
    .join("\n")
}

/// A speaking section in one line: its lines, and its windows, about so
/// many until spoken (`speakingText`).
fn speaking_text(s: &SpeakingSection, plan: &ClipPlan) -> String {
    let windows: Vec<_> = plan
        .items
        .iter()
        .filter_map(PlanItem::as_generate)
        .filter(|i| i.section == s.id)
        .collect();
    let estimated = windows.iter().any(|w| w.estimated);
    let count = format!(
        "{}{}",
        if estimated { "about " } else { "" },
        plural(windows.len(), "window")
    );
    format!(
        "speaking, {} ({count}): {}",
        plural(s.lines.len(), "line"),
        s.prompt
    )
}

/// A join in a word or two (`joinText`).
fn join_text(j: Option<&Join>) -> String {
    match j {
        Some(j) if j.kind == JoinKind::Crossfade => {
            format!("{} s crossfade", num(j.secs.unwrap_or(1.0)))
        }
        Some(j) if j.kind == JoinKind::Transition => "transition".to_string(),
        _ => "cut".to_string(),
    }
}

/// The spec in a few lines, for the checkpoint and the step output
/// (`specSummary`).
pub fn spec_summary(
    spec: &SequenceSpec,
    plan: &ClipPlan,
    estimate: &RunEstimate,
    notes: &[String],
) -> String {
    let sections = spec.sections.iter().enumerate().map(|(i, s)| {
        let join = if i > 0 {
            format!("{} → ", join_text(spec.joins.get(i - 1)))
        } else {
            String::new()
        };
        let what = match s {
            Section::Generated(g) => format!("{} s, generated: {}", num(g.seconds), g.prompt),
            Section::Speaking(sp) => speaking_text(sp, plan),
            Section::Existing(e) => format!(
                "existing clip {}{}",
                e.path,
                e.in_secs
                    .map(|t| format!(" from {} s", num(t)))
                    .unwrap_or_default()
            ),
        };
        format!("{}. {join}**{}** — {what}", i + 1, s.id())
    });
    let mut sound: Vec<String> = Vec::new();
    if spec.sound.clip_sound {
        sound.push("the clips’ own sound".to_string());
    }
    sound.extend(
        spec.sound
            .music
            .iter()
            .map(|m| format!("music \"{}\" under {}", m.caption, m.sections.join(", "))),
    );
    if !spec.sound.narration.is_empty() {
        sound.push(plural(spec.sound.narration.len(), "narration line"));
    }
    let mut lines = vec![
        format!("**{}** — {}", spec.title, spec.style),
        String::new(),
    ];
    lines.extend(sections);
    lines.push(String::new());
    lines.push(format!(
        "Sound: {}.",
        if sound.is_empty() {
            "none".to_string()
        } else {
            sound.join("; ")
        }
    ));
    lines.push(format!(
        "{}×{} at {} fps; re-anchor {}.",
        plan.width,
        plan.height,
        plan.fps,
        if spec.reanchor_every > 0 {
            format!("every {} clips", spec.reanchor_every)
        } else {
            "off".to_string()
        }
    ));
    lines.push(estimate.note.clone());
    if !notes.is_empty() {
        lines.push(String::new());
        lines.extend(notes.iter().map(|n| format!("- {n}")));
    }
    lines.join("\n")
}

/// The tiles a check sheet shows, by their numbers on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckTiles {
    /// What the clip was asked for.
    pub prompt: String,
    /// The picture the clip had to start from.
    pub start: Option<u32>,
    /// The section's keyframe.
    pub keyframe: Option<u32>,
    /// The clip's first, middle and last frames.
    pub frames: [u32; 3],
}

/// The check turn's message (`checkPrompt`). Two questions and nothing
/// else: a model asked whether a clip is "good" grades craft, which is not
/// what a seam needs.
pub fn check_prompt(o: &CheckTiles) -> String {
    let [first, mid, last] = o.frames;
    let tiles: Vec<String> = [
        o.start
            .map(|s| format!("Tile {s} is the picture the clip had to start from.")),
        o.keyframe
            .map(|k| format!("Tile {k} is the section's keyframe.")),
        Some(format!(
            "Tiles {first}, {mid} and {last} are the clip's first, middle and last frames."
        )),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut lines = vec![
        format!("The sheet shows numbered tiles. {}", tiles.join(" ")),
        String::new(),
        format!("The clip was asked for: {}", o.prompt),
        String::new(),
        "Answer two questions, nothing else:".to_string(),
    ];
    lines.push(match o.start {
        Some(s) => format!(
            "1. Does tile {first} continue tile {s}: the same subject, place and light, with no jump?"
        ),
        None => format!("1. Does tile {first} show what the clip was asked for?"),
    });
    lines.push(match o.keyframe {
        Some(k) => {
            format!("2. Do tiles {mid} and {last} still show tile {k}'s subject, with its look?")
        }
        None => {
            format!("2. Do tiles {mid} and {last} still show the same subject as tile {first}?")
        }
    });
    lines.push(String::new());
    lines.push(
        "Small changes of pose, angle and lighting are fine. A different animal, person or place, a sudden cut, or a subject that has melted or vanished is not."
            .to_string(),
    );
    lines.push(
        "Call submit_clip_check with ok true when both answers are yes; else ok false and the problem."
            .to_string(),
    );
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::estimate::estimate_run;
    use super::super::plan::plan_clips;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;

    #[test]
    fn the_spec_prompt_drops_its_blank_lines() {
        let p = spec_prompt("a fox", "", "Files: none");
        assert!(p.starts_with("Write the spec for one long generated video.\nThe brief:\na fox\nWhat the run has to work with:\n\nFiles: none\nRules:\n"));
        assert!(p.ends_with("\nCall submit_sequence_spec once with the whole spec."));
        let with = spec_prompt("a fox", "ten minutes", "c");
        assert!(with.contains("a fox\n\nWhat the user decided:\nten minutes\nWhat the run"));
    }

    #[test]
    fn the_interview_ends_on_its_marker() {
        let p = interview_prompt("a fox", "ctx");
        assert!(p.starts_with("You are planning one long generated video with the user. They gave this brief:\n\na fox\n\nWhat the run has to work with:\n\nctx\n"));
        assert!(p.ends_with("end with the line INTERVIEW DONE."));
    }

    #[test]
    fn a_retry_quotes_the_last_spec_as_js_writes_it() {
        let p = spec_retry_prompt(
            &["sections[0].seconds: missing".into()],
            Some(&json!({ "title": "x", "seconds": 60.0 })),
        );
        assert_eq!(
            p,
            "Your last spec:\n```json\n{\n  \"seconds\": 60,\n  \"title\": \"x\"\n}\n```\n\nIt could not be used. Fix exactly these, keep everything else, and submit the whole spec again:\n- sections[0].seconds: missing\n\nCall submit_sequence_spec."
        );
        assert!(spec_retry_prompt(&[], None).starts_with("It could not be used."));
    }

    #[test]
    fn the_summary_says_each_section_its_join_and_the_sound() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let estimate = estimate_run(&plan, None, Some(&spec.sound));
        let s = spec_summary(&spec, &plan, &estimate, &["Re-anchoring is on.".into()]);
        assert!(s.starts_with("**Fox seasons** — a red fox, natural light, documentary look\n\n1. **snow** — 60 s, generated: a fox walking through deep snow\n2. transition → **forest** — 60 s, generated: a fox in a sunny summer forest\n\nSound: the clips’ own sound; music \"gentle solo piano\" under snow, forest.\n1280×704 at 24 fps; re-anchor every 6 clips.\n"));
        assert!(s.ends_with("\n\n- Re-anchoring is on."));
    }

    #[test]
    fn the_check_asks_two_questions_about_the_tiles() {
        let p = check_prompt(&CheckTiles {
            prompt: "a fox".into(),
            start: Some(1),
            keyframe: None,
            frames: [2, 3, 4],
        });
        assert!(p.starts_with("The sheet shows numbered tiles. Tile 1 is the picture the clip had to start from. Tiles 2, 3 and 4 are the clip's first, middle and last frames.\n\nThe clip was asked for: a fox\n"));
        assert!(p.contains("1. Does tile 2 continue tile 1: the same subject"));
        assert!(p.contains("2. Do tiles 3 and 4 still show the same subject as tile 2?"));
        let k = check_prompt(&CheckTiles {
            prompt: "a fox".into(),
            start: None,
            keyframe: Some(1),
            frames: [2, 3, 4],
        });
        assert!(k.contains("1. Does tile 2 show what the clip was asked for?"));
        assert!(k.contains("2. Do tiles 3 and 4 still show tile 1's subject, with its look?"));
    }
}
