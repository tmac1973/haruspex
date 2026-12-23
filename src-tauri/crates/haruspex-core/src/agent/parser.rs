//! Tool-call parser: structured JSON, Qwen `<tool_call>` XML, Hermes `<function=...>`,
//! `use_tool` unwrapping, `<think>` + fence stripping, and truncation validation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::agent::types::ModelResponse;
use crate::tools::ToolDefinition;

const USE_TOOL: &str = "use_tool";
static TOOL_CALL_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_tool_call_id() -> String {
    let n = TOOL_CALL_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("call_{n}")
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedToolCall {
    pub name: String,
    pub arguments: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Map<String, Value>,
    /// Original `use_tool` wrapper call before unwrapping, preserved in history.
    pub wire: Option<(String, Map<String, Value>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolCallResolution {
    Calls(Vec<ResolvedToolCall>),
    Rejected(String),
    None,
}

/// Remove `<think>...</think>` blocks, in any letter case, and everything
/// from a `<think>` that is never closed to the end.
pub fn strip_think_blocks(content: &str) -> String {
    static CLOSED: OnceLock<Regex> = OnceLock::new();
    let closed = CLOSED.get_or_init(|| Regex::new(r"(?is)<think>.*?</think>").unwrap());
    let without_closed = closed.replace_all(content, "");
    if let Some(idx) = without_closed.to_ascii_lowercase().find("<think>") {
        without_closed[..idx].to_string()
    } else {
        without_closed.into_owned()
    }
}

/// Strip `<think>` blocks and top-level fenced code blocks before scanning prose
/// for fallback XML/function tool-call markup. Fences inside an open `<tool_call>`
/// or `<function=...>` call are preserved verbatim.
pub fn strip_non_tool_text(content: &str) -> String {
    let without_think = strip_think_blocks(content);
    if !without_think.contains("```") && !without_think.contains("~~~") {
        return without_think;
    }
    static OPEN_CALL: OnceLock<Regex> = OnceLock::new();
    static CLOSE_CALL: OnceLock<Regex> = OnceLock::new();
    static FENCE_RE: OnceLock<Regex> = OnceLock::new();
    let open_re = OPEN_CALL.get_or_init(|| Regex::new(r"<tool_call>|<function=[a-zA-Z_]").unwrap());
    let close_re = CLOSE_CALL.get_or_init(|| Regex::new(r"</tool_call>|</function>").unwrap());
    let fence_re = FENCE_RE.get_or_init(|| Regex::new(r"^(`{3,}|~{3,})").unwrap());

    let mut out = Vec::new();
    let mut fence: Option<String> = None;
    let mut in_call = false;

    for line in without_think.split('\n') {
        let trimmed = line.trim_start();
        if let Some(ref f) = fence {
            if trimmed.starts_with(f.as_str()) && trimmed[f.len()..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if !in_call {
            if let Some(m) = fence_re.find(trimmed) {
                fence = Some(m.as_str().to_string());
                continue;
            }
        }
        if open_re.is_match(line) {
            in_call = true;
        }
        if close_re.is_match(line) {
            in_call = false;
        }
        out.push(line);
    }
    out.join("\n")
}

pub fn has_tool_calls(content: &str) -> bool {
    content.contains("<tool_call>")
}

pub fn has_function_style_tool_calls(content: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<function=[a-zA-Z_]\w*").unwrap())
        .is_match(content)
}

pub fn strip_tool_call_xml(content: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)<tool_call>.*?</tool_call>").unwrap())
        .replace_all(content, "")
        .trim()
        .to_string()
}

pub fn extract_tool_calls(content: &str) -> Vec<ParsedToolCall> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?s)<tool_call>\s*(.*?)\s*</tool_call>").unwrap());
    let mut calls = Vec::new();
    for cap in re.captures_iter(content) {
        let inner = &cap[1];
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(inner) {
            if let (Some(Value::String(name)), Some(Value::Object(args))) =
                (obj.get("name"), obj.get("arguments"))
            {
                calls.push(ParsedToolCall {
                    name: name.clone(),
                    arguments: args.clone(),
                });
                continue;
            }
        }
        if has_function_style_tool_calls(inner) {
            if let Ok(fn_calls) = parse_function_style_tool_calls(inner) {
                calls.extend(fn_calls);
            }
        }
    }
    calls
}

fn coerce_function_style_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    match trimmed {
        "" => return Value::String(String::new()),
        "null" => return Value::Null,
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        if trimmed == n.to_string() {
            return Value::Number(n.into());
        }
    }
    if trimmed.contains('.') {
        if let Ok(f) = trimmed.parse::<f64>() {
            if let Some(num) = serde_json::Number::from_f64(f) {
                return Value::Number(num);
            }
        }
    }
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<Value>(trimmed).is_ok()
    {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            return v;
        }
    }
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return Value::String(trimmed[1..trimmed.len() - 1].to_string());
    }
    Value::String(trimmed.to_string())
}

/// Parse `<function=NAME><parameter=KEY>VALUE...</function>` blocks.
/// Rejects duplicate parameter keys within a single function block.
pub fn parse_function_style_tool_calls(content: &str) -> Result<Vec<ParsedToolCall>, String> {
    static FN_OPEN: OnceLock<Regex> = OnceLock::new();
    static PARAM_OPEN: OnceLock<Regex> = OnceLock::new();
    let fn_re =
        FN_OPEN.get_or_init(|| Regex::new(r"<function=([a-zA-Z_][a-zA-Z0-9_]*)\s*>").unwrap());
    let param_re =
        PARAM_OPEN.get_or_init(|| Regex::new(r"<parameter=([a-zA-Z_][a-zA-Z0-9_]*)\s*>").unwrap());

    let matches: Vec<_> = fn_re.captures_iter(content).collect();
    let mut calls = Vec::new();
    for (idx, cap) in matches.iter().enumerate() {
        let name = cap[1].to_string();
        let body_start = cap.get(0).unwrap().end();
        let next_fn_start = matches
            .get(idx + 1)
            .map(|m| m.get(0).unwrap().start())
            .unwrap_or(content.len());
        let slice = &content[body_start..next_fn_start];
        let body_end = slice.find("</function>").unwrap_or(slice.len());
        let body = &slice[..body_end];

        let p_matches: Vec<_> = param_re.captures_iter(body).collect();
        let mut args = Map::new();
        for (pi, pcap) in p_matches.iter().enumerate() {
            let key = pcap[1].to_string();
            let val_start = pcap.get(0).unwrap().end();
            let next_p_start = p_matches
                .get(pi + 1)
                .map(|m| m.get(0).unwrap().start())
                .unwrap_or(body.len());
            let raw_slice = &body[val_start..next_p_start];
            let val_end = raw_slice.find("</parameter>").unwrap_or(raw_slice.len());
            let raw = &raw_slice[..val_end];
            if args.contains_key(&key) {
                return Err(format!(
                    "duplicate parameter '{key}' in call to '{name}' — ambiguous, refusing to guess"
                ));
            }
            args.insert(key, coerce_function_style_value(raw));
        }
        calls.push(ParsedToolCall {
            name,
            arguments: args,
        });
    }
    Ok(calls)
}

fn missing_required_arg(
    call: &ResolvedToolCall,
    tools: Option<&[ToolDefinition]>,
) -> Option<String> {
    let tool = tools?.iter().find(|t| t.function.name == call.name)?;
    let required = tool.function.parameters.get("required")?.as_array()?;
    for key_val in required {
        let Some(key) = key_val.as_str() else {
            continue;
        };
        match call.arguments.get(key) {
            None | Some(Value::Null) => return Some(key.to_string()),
            Some(Value::String(s)) if s.is_empty() => return Some(key.to_string()),
            _ => {}
        }
    }
    None
}

fn inner_arguments(raw: Option<&Value>) -> Map<String, Value> {
    match raw {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Map::new()
            } else {
                serde_json::from_str::<Value>(trimmed)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default()
            }
        }
        _ => Map::new(),
    }
}

/// Unwrap `use_tool({ name, arguments })` into a direct call to `name`.
pub fn unwrap_use_tool(call: ResolvedToolCall) -> ResolvedToolCall {
    if call.name != USE_TOOL {
        return call;
    }
    let target = call
        .arguments
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if target.is_empty() || target == USE_TOOL {
        return call;
    }
    let mut merged = Map::new();
    for (k, v) in &call.arguments {
        if k != "name" && k != "arguments" {
            merged.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in inner_arguments(call.arguments.get("arguments")) {
        merged.insert(k, v);
    }
    ResolvedToolCall {
        id: call.id,
        name: target.to_string(),
        arguments: merged,
        wire: Some((call.name, call.arguments)),
    }
}

fn resolve_structured_calls(
    response: &ModelResponse,
    tools: Option<&[ToolDefinition]>,
) -> Option<ToolCallResolution> {
    if response.tool_calls.is_empty() {
        return None;
    }
    let truncated = response.finish_reason == "length";
    let mut parsed = Vec::new();
    let mut unparseable: Option<&str> = None;

    for tc in &response.tool_calls {
        let raw = tc.function.arguments.trim();
        let args = if raw.is_empty() {
            Map::new()
        } else {
            match serde_json::from_str::<Value>(raw) {
                Ok(Value::Object(m)) => m,
                // How some servers write a call with no arguments.
                Ok(Value::Null) => Map::new(),
                _ => {
                    unparseable.get_or_insert(&tc.function.name);
                    continue;
                }
            }
        };
        parsed.push(ResolvedToolCall {
            id: tc.id.clone(),
            name: tc.function.name.clone(),
            arguments: args,
            wire: None,
        });
    }

    if let Some(name) = unparseable {
        // The whole reply: running only the calls that parsed would leave
        // the model thinking that every one of them ran.
        return Some(ToolCallResolution::Rejected(if truncated {
            "truncated tool call arguments".into()
        } else {
            format!("the arguments of {name} are not a JSON object, so no call in that reply ran")
        }));
    }
    if truncated {
        for call in &parsed {
            if let Some(missing) = missing_required_arg(call, tools) {
                return Some(ToolCallResolution::Rejected(format!(
                    "the response hit its output limit while writing the \"{missing}\" argument to {}, so the call arrived without it",
                    call.name
                )));
            }
        }
    }
    if !parsed.is_empty() {
        Some(ToolCallResolution::Calls(parsed))
    } else {
        None
    }
}

/// Why a call written as text can't be read, when one can't: a block that
/// holds JSON or `<function=` but no whole call. A `<tool_call>` that prose
/// only mentions is not one.
fn malformed_text_call(visible: &str) -> Option<String> {
    for block in visible.split("<tool_call>").skip(1) {
        let (inner, closed) = match block.split_once("</tool_call>") {
            Some((inner, _)) => (inner, true),
            None => (block, false),
        };
        let inner = inner.trim();
        let problem = if inner.starts_with("<function=") {
            match parse_function_style_tool_calls(inner) {
                Err(reason) => reason,
                Ok(_) => continue,
            }
        } else if !inner.starts_with('{') {
            continue;
        } else if !closed {
            "a <tool_call> block has no </tool_call>".to_string()
        } else if extract_tool_calls(&format!("<tool_call>{inner}</tool_call>")).is_empty() {
            "a <tool_call> block is not a JSON object with a name and arguments".to_string()
        } else {
            continue;
        };
        return Some(format!("{problem}, so no call in that reply ran"));
    }
    None
}

fn resolve_raw_tool_calls(
    response: &ModelResponse,
    tools: Option<&[ToolDefinition]>,
) -> ToolCallResolution {
    if let Some(res) = resolve_structured_calls(response, tools) {
        return res;
    }
    let Some(content) = response.content.as_deref() else {
        return ToolCallResolution::None;
    };
    let visible = strip_non_tool_text(content);
    let truncated = response.finish_reason == "length";
    if truncated && (has_tool_calls(&visible) || has_function_style_tool_calls(&visible)) {
        return ToolCallResolution::Rejected("response truncated mid tool call".into());
    }
    if tools.is_some_and(|t| !t.is_empty()) {
        if let Some(reason) = malformed_text_call(&visible) {
            return ToolCallResolution::Rejected(reason);
        }
    }
    if has_tool_calls(&visible) {
        let calls = extract_tool_calls(&visible);
        if !calls.is_empty() {
            return ToolCallResolution::Calls(
                calls
                    .into_iter()
                    .map(|tc| ResolvedToolCall {
                        id: next_tool_call_id(),
                        name: tc.name,
                        arguments: tc.arguments,
                        wire: None,
                    })
                    .collect(),
            );
        }
    }
    if has_function_style_tool_calls(&visible) {
        return match parse_function_style_tool_calls(&visible) {
            Ok(calls) => ToolCallResolution::Calls(
                calls
                    .into_iter()
                    .map(|tc| ResolvedToolCall {
                        id: next_tool_call_id(),
                        name: tc.name,
                        arguments: tc.arguments,
                        wire: None,
                    })
                    .collect(),
            ),
            Err(reason) => ToolCallResolution::Rejected(reason),
        };
    }
    ToolCallResolution::None
}

/// Resolve structured or text-fallback tool calls from `response`, unwrapping
/// `use_tool` when offered and rejecting truncated calls missing required args.
pub fn resolve_tool_calls(
    response: &ModelResponse,
    tools: Option<&[ToolDefinition]>,
) -> ToolCallResolution {
    let resolution = resolve_raw_tool_calls(response, tools);
    let has_use_tool = tools
        .map(|ts| ts.iter().any(|t| t.function.name == USE_TOOL))
        .unwrap_or(false);
    let ToolCallResolution::Calls(calls) = resolution else {
        return resolution;
    };
    if !has_use_tool {
        return ToolCallResolution::Calls(calls);
    }
    let unwrapped: Vec<ResolvedToolCall> = calls.into_iter().map(unwrap_use_tool).collect();
    if response.finish_reason == "length" {
        for call in &unwrapped {
            if call.wire.is_none() {
                continue;
            }
            if let Some(missing) = missing_required_arg(call, tools) {
                return ToolCallResolution::Rejected(format!(
                    "the response hit its output limit while writing the \"{missing}\" argument to {}, so the call arrived without it",
                    call.name
                ));
            }
        }
    }
    ToolCallResolution::Calls(unwrapped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{WireToolCall, WireToolCallFunction};
    use serde_json::json;

    #[test]
    fn think_blocks_go_in_any_case_closed_or_not() {
        assert_eq!(strip_think_blocks("no thoughts"), "no thoughts");
        assert_eq!(strip_think_blocks("<think>a</think>Answer"), "Answer");
        assert_eq!(strip_think_blocks("<THINK>a</Think>Answer"), "Answer");
        assert_eq!(
            strip_think_blocks("<think>multi\nline</think>A"),
            "A",
            "a block spans lines"
        );
        assert_eq!(
            strip_think_blocks("one <think>a</think>two <think>b</think>three"),
            "one two three"
        );
        assert_eq!(strip_think_blocks("Answer<think>still going"), "Answer");
        assert_eq!(
            strip_think_blocks("<think>a</think>Answer <Think>more"),
            "Answer "
        );
        // A closing tag with no opener is the model's text, and stays.
        assert_eq!(strip_think_blocks("a</think>b"), "a</think>b");
    }

    #[test]
    fn strip_non_tool_text_strips_top_level_fences_but_keeps_fences_inside_tool_calls() {
        let input = "Prose\n```xml\n<tool_call>{\"name\":\"fake\",\"arguments\":{}}</tool_call>\n```\n<tool_call>{\"name\":\"fs_write_text\",\"arguments\":{\"path\":\"a.md\",\"content\":\"```rs\\nfn main() {}\\n```\"}}</tool_call>";
        let stripped = strip_non_tool_text(input);
        assert!(!stripped.contains("fake"));
        assert!(stripped.contains("fs_write_text"));
        assert!(stripped.contains("fn main()"));
    }

    #[test]
    fn parses_function_style_and_rejects_duplicate_params() {
        let ok = "<function=web_search><parameter=query>rust async</parameter><parameter=limit>5</parameter></function>";
        let calls = parse_function_style_tool_calls(ok).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "web_search");
        assert_eq!(calls[0].arguments["limit"], json!(5));

        let dup = "<function=fs_write_text><parameter=content>a</parameter><parameter=content>b</parameter></function>";
        assert!(parse_function_style_tool_calls(dup).is_err());
    }

    #[test]
    fn unwraps_use_tool_and_validates_truncated_required_args() {
        let tools = vec![
            ToolDefinition::function("use_tool", "proxy", json!({ "type": "object" })),
            ToolDefinition::function(
                "fs_write_text",
                "write",
                json!({ "type": "object", "required": ["path", "content"] }),
            ),
        ];
        let resp = ModelResponse {
            tool_calls: vec![WireToolCall {
                id: "tc_1".into(),
                kind: "function".into(),
                function: WireToolCallFunction {
                    name: "use_tool".into(),
                    arguments: r#"{"name":"fs_write_text","arguments":{"path":"out.md"}}"#.into(),
                },
            }],
            finish_reason: "length".into(),
            ..Default::default()
        };
        let res = resolve_tool_calls(&resp, Some(&tools));
        assert!(matches!(res, ToolCallResolution::Rejected(msg) if msg.contains("content")));
    }

    #[test]
    fn a_text_call_that_cannot_be_read_is_rejected_and_prose_is_not() {
        let tools = [ToolDefinition::function(
            "fs_read_text",
            "read",
            serde_json::json!({ "type": "object" }),
        )];
        let resolve = |text: &str, tools: Option<&[ToolDefinition]>| {
            let response = ModelResponse {
                content: Some(text.into()),
                finish_reason: "stop".into(),
                ..Default::default()
            };
            resolve_tool_calls(&response, tools)
        };
        let good = r#"<tool_call>{"name":"fs_read_text","arguments":{"path":"a"}}</tool_call>"#;
        for bad in [
            r#"<tool_call>{"name":"fs_read_text","arguments":{"path":}}</tool_call>"#.to_string(),
            r#"<tool_call>{"name":"fs_read_text","arguments":{"path":"a"}}"#.to_string(),
            format!("{good}\n<tool_call>{{\"name\": </tool_call>"),
        ] {
            let got = resolve(&bad, Some(&tools));
            assert!(
                matches!(got, ToolCallResolution::Rejected(_)),
                "{bad}: {got:?}"
            );
        }
        assert!(matches!(
            resolve(good, Some(&tools)),
            ToolCallResolution::Calls(calls) if calls.len() == 1
        ));
        let prose = "Qwen writes a call inside <tool_call> tags.";
        assert_eq!(resolve(prose, Some(&tools)), ToolCallResolution::None);
        // A turn with no tools only writes about them.
        let sample = r#"<tool_call>{"name": oops}</tool_call>"#;
        assert_eq!(resolve(sample, None), ToolCallResolution::None);
    }
}
