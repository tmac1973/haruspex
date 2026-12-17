//! The calls a `haruspex_feedback` report carries: the turn's last few, and
//! earlier failures of the tool it reports on, as the window's
//! `traceFromMessages` (`src/lib/harnessFeedback/report.ts`) keeps them. A
//! model will sometimes blame a tool for its own mistake; the trace is how a
//! reader tells the two apart.

use serde_json::{json, Value};

use crate::agent::types::ChatMessage;
use crate::tools::native::feedback::FEEDBACK_TOOL;

/// The last calls of the turn a report carries, as the window's
/// `traceFromMessages` (`src/lib/harnessFeedback/report.ts`) keeps them.
const TRACE_CALLS: usize = 5;
/// Failed calls to the reported tool kept however far back they were: a
/// model reports after working around a problem, by which time the calls
/// that show it can be well behind the last few.
const MATCHING_FAILURES: usize = 3;
const ARGS_CHARS: usize = 600;
const RESULT_CHARS: usize = 1500;
/// An error is the evidence, so more of it is kept.
const ERROR_CHARS: usize = 4000;
/// What ends a cut trace entry: this copy's cut, not the tool's (#1032).
const CUT_MARK: &str = "cut from this copy; the run had them";

/// `text` cut to `max` characters, saying how much went.
fn clip_counted(text: &str, max: usize) -> String {
    let len = text.chars().count();
    if len <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}… [{} more chars {CUT_MARK}]", len - max)
}

/// A result that reads as a failure. Core keeps no error flag in the
/// transcript, so this goes by the words, as the window's
/// `isToolErrorResult` does, and by `run_command`'s exit code.
fn reads_as_failure(result: &str) -> bool {
    let r = result.trim_start();
    if r.starts_with("{\"error\"")
        || r.starts_with("Error")
        || r.starts_with("Lint failed")
        || r.starts_with("Command killed")
    {
        return true;
    }
    r.strip_prefix("Exit code: ")
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|code| code != "0")
}

/// The last [`TRACE_CALLS`] tool calls in `messages`, oldest first, each
/// with its result, plus the latest few failed calls to `tool` from earlier.
/// Calls to `haruspex_feedback` itself are the report, so they are left out.
pub fn trace_from_messages(messages: &[ChatMessage], tool: Option<&str>) -> Vec<Value> {
    let results: std::collections::HashMap<&str, String> = messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| Some((m.tool_call_id.as_deref()?, m.text())))
        .collect();
    let calls: Vec<(String, bool, Value)> = messages
        .iter()
        .filter(|m| m.role == "assistant")
        .flat_map(|m| m.tool_calls.iter().flatten())
        .filter(|call| call.function.name != FEEDBACK_TOOL)
        .map(|call| {
            let result = results.get(call.id.as_str());
            let error = result.is_some_and(|r| reads_as_failure(r));
            let entry = json!({
                "tool": call.function.name,
                "args": clip_counted(&call.function.arguments, ARGS_CHARS),
                "result": result.map_or_else(
                    || "(no result yet)".to_string(),
                    |r| clip_counted(r, if error { ERROR_CHARS } else { RESULT_CHARS }),
                ),
                "error": error,
            });
            (call.function.name.clone(), error, entry)
        })
        .collect();
    let first_kept = calls.len().saturating_sub(TRACE_CALLS);
    let mut failures: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, (name, error, _))| *error && Some(name.as_str()) == tool)
        .map(|(i, _)| i)
        .collect();
    let failures = failures.split_off(failures.len().saturating_sub(MATCHING_FAILURES));
    calls
        .into_iter()
        .enumerate()
        .filter(|(i, _)| *i >= first_kept || failures.contains(i))
        .map(|(_, (_, _, entry))| entry)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, args: &str) -> crate::agent::types::WireToolCall {
        crate::agent::types::WireToolCall {
            id: id.into(),
            kind: "function".into(),
            function: crate::agent::types::WireToolCallFunction {
                name: name.into(),
                arguments: args.into(),
            },
        }
    }

    #[test]
    fn a_trace_keeps_the_last_calls_and_the_reported_tools_failures() {
        let mut messages = vec![ChatMessage::user("build it")];
        // An early failure of the reported tool, then six other calls.
        messages.push(ChatMessage::assistant_with_tools(
            None,
            vec![call("c0", "run_command", r#"{"command":"make"}"#)],
        ));
        messages.push(ChatMessage::tool(
            "c0",
            "Exit code: 2 (40ms)\nmake: *** no rule",
        ));
        for i in 1..=6 {
            let id = format!("c{i}");
            messages.push(ChatMessage::assistant_with_tools(
                None,
                vec![call(&id, "fs_read_text", "{}")],
            ));
            messages.push(ChatMessage::tool(&id, "x".repeat(2000)));
        }
        // This round: the report itself, with no result yet.
        messages.push(ChatMessage::assistant_with_tools(
            None,
            vec![call("fb", FEEDBACK_TOOL, "{}")],
        ));

        let trace = trace_from_messages(&messages, Some("run_command"));
        assert_eq!(trace.len(), 6);
        assert_eq!(trace[0]["tool"], "run_command");
        assert_eq!(trace[0]["error"], true);
        assert!(trace[1..].iter().all(|e| e["tool"] == "fs_read_text"));
        assert_eq!(trace[1]["error"], false);
        let cut = trace[1]["result"].as_str().unwrap();
        assert!(
            cut.ends_with(&format!("[500 more chars {CUT_MARK}]")),
            "{cut}"
        );

        assert_eq!(
            trace_from_messages(&messages, Some("fs_read_text")).len(),
            5
        );
    }

    #[test]
    fn a_result_reads_as_a_failure_by_its_words_or_exit_code() {
        assert!(reads_as_failure("Error: no such file"));
        assert!(reads_as_failure("Exit code: 1 (3ms)"));
        assert!(reads_as_failure(
            "Command killed (timeout or cancellation) after 9ms."
        ));
        assert!(!reads_as_failure("Exit code: 0 (3ms)\nok"));
        assert!(!reads_as_failure("Wrote 3 lines."));
    }
}
