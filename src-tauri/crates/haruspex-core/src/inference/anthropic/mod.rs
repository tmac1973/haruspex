//! The Anthropic Messages API, spoken behind the OpenAI-compatible client.
//!
//! Every caller builds an OpenAI chat-completions body. When a request's
//! [`Wire`](super::client::Wire) is `Anthropic`, [`InferenceClient`] hands
//! the body to [`to_messages_request`], sends it to `/v1/messages`, and turns
//! what comes back into the same [`StreamChunk`]s (or, without streaming, the
//! same completion JSON) an OpenAI server would have produced. Nothing above
//! the client knows which wire it spoke.
//!
//! The assistant's content blocks, exactly as they arrived (thinking with its
//! signature, text, tool calls, a fallback marker), travel back in the
//! message's `reasoning_details` as one [`CONTENT_DETAIL`] entry. When the
//! message still says what those blocks say, the next request replays them
//! byte for byte, which keeps the prompt cache and the model's earlier
//! thinking. When the history was edited (the context fit trims messages), the
//! message is rebuilt from its text and tool calls without the thinking.
//!
//! [`InferenceClient`]: super::client::InferenceClient

use serde_json::{json, Map, Value};

use super::sse::{
    ServedBy, StreamChunk, StreamDelta, StreamUsage, ToolCallDelta, ToolCallFunctionDelta,
};

/// The API version every request pins. It refuses sampling parameters,
/// which [`to_messages_request`] never sends.
pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Betas every request opts into: refusal fallbacks and the history-editing
/// check's `drop_block`, which drops a stale thinking block instead of
/// failing the request.
const BETAS: &str = "server-side-fallback-2026-07-01,thinking-binding-controls-2026-08-01";

/// The `reasoning_details` entry that carries a reply's content blocks.
pub const CONTENT_DETAIL: &str = "anthropic.content";

/// Output ceiling when the body names none; the API requires one.
const DEFAULT_MAX_TOKENS: u64 = 16_000;

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// Models that accept the server-side `fallbacks` parameter.
const FALLBACK_MODELS: [&str; 10] = [
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
    "claude-fable-5",
    "claude-fable-5-1",
    "claude-fable-5-2",
    "claude-mythos-5-1",
    "claude-mythos-5-2",
];

/// Older models that take neither adaptive thinking nor `effort`.
const LEGACY_MARKERS: [&str; 8] = [
    "claude-3",
    "haiku-4-5",
    "sonnet-4-5",
    "opus-4-5",
    "opus-4-1",
    "opus-4-0",
    "sonnet-4-0",
    "opus-4-2",
];

fn is_legacy(model: &str) -> bool {
    LEGACY_MARKERS.iter().any(|m| model.contains(m))
}

/// The most output `model` accepts in `max_tokens`; more is refused with a 400.
fn max_output_of(model: &str) -> u64 {
    if is_legacy(model) {
        64_000
    } else {
        128_000
    }
}

/// The Messages endpoint for a request URL. Callers build the OpenAI path
/// (`…/v1/chat/completions`); any other URL is taken as already pointing at
/// the Messages endpoint.
pub fn messages_url(url: &str) -> String {
    match url.strip_suffix("/chat/completions") {
        Some(base) => format!("{base}/messages"),
        None => url.to_string(),
    }
}

/// The caller's headers with the bearer key moved to `x-api-key` and the
/// version and betas added.
pub fn messages_headers(
    headers: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("authorization") {
            let key = v
                .strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
                .unwrap_or(v);
            out.insert("x-api-key".into(), key.to_string());
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    out.insert("anthropic-version".into(), ANTHROPIC_VERSION.into());
    out.insert("anthropic-beta".into(), BETAS.into());
    out
}

// ---------------------------------------------------------------------------
// Request: OpenAI chat completions -> Messages
// ---------------------------------------------------------------------------

/// Turn an OpenAI chat-completions body into a Messages API body.
pub fn to_messages_request(body: &Value) -> Value {
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    let mut out = Map::new();
    out.insert("model".into(), json!(model));
    out.insert(
        "max_tokens".into(),
        json!(body
            .get("max_tokens")
            .or_else(|| body.get("max_completion_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_MAX_TOKENS)
            .min(max_output_of(model))),
    );
    if body.get("stream").and_then(Value::as_bool) == Some(true) {
        out.insert("stream".into(), json!(true));
    }

    let raw = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let (system, messages) = convert_messages(&raw);
    if !system.is_empty() {
        out.insert("system".into(), Value::Array(system));
    }
    out.insert("messages".into(), Value::Array(messages));

    let tools = convert_tools(body.get("tools"));
    let has_tools = !tools.is_empty();
    if has_tools {
        out.insert("tools".into(), Value::Array(tools));
        if let Some(tc) = convert_tool_choice(body.get("tool_choice")) {
            out.insert("tool_choice".into(), tc);
        }
    }

    // Sampling parameters are left out: the pinned version refuses them.

    if !is_legacy(model) {
        out.insert(
            "thinking".into(),
            json!({
                "type": "adaptive",
                "display": "summarized",
                "block_binding": { "prefix_mismatch_behavior": "drop_block" }
            }),
        );
        if let Some(effort) = effort_of(body) {
            out.insert("output_config".into(), json!({ "effort": effort }));
        }
    }

    // Automatic prompt caching: the newest cacheable block is marked, so an
    // agent loop rereads its history at a tenth of the price.
    out.insert("cache_control".into(), json!({ "type": "ephemeral" }));

    if FALLBACK_MODELS.contains(&model) {
        out.insert("fallbacks".into(), json!("default"));
    }
    Value::Object(out)
}

/// The effort the body asks for: OpenRouter's `reasoning.effort`, or `low`
/// when a template kwarg turns thinking off (current models can't turn it
/// off; `low` is the least they think).
fn effort_of(body: &Value) -> Option<&'static str> {
    if let Some(e) = body
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_str)
    {
        let e = if e == "minimal" || e == "none" {
            "low"
        } else {
            e
        };
        return EFFORTS.iter().copied().find(|x| *x == e);
    }
    let off = body
        .get("chat_template_kwargs")
        .and_then(Value::as_object)
        .is_some_and(|kw| kw.values().any(|v| v == &json!(false)));
    off.then_some("low")
}

fn convert_tools(tools: Option<&Value>) -> Vec<Value> {
    let Some(arr) = tools.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|t| {
            let f = t.get("function").unwrap_or(t);
            let name = f.get("name")?.as_str()?;
            let mut tool = Map::new();
            tool.insert("name".into(), json!(name));
            if let Some(d) = f.get("description").and_then(Value::as_str) {
                if !d.is_empty() {
                    tool.insert("description".into(), json!(d));
                }
            }
            let schema = f
                .get("parameters")
                .filter(|p| p.is_object())
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            tool.insert("input_schema".into(), schema);
            Some(Value::Object(tool))
        })
        .collect()
}

/// `none` stays `none`; everything else becomes `auto`. Forcing a tool
/// (`required`, or a named function) is refused by current models; callers
/// that force one also say so in the prompt.
fn convert_tool_choice(tc: Option<&Value>) -> Option<Value> {
    let tc = tc?;
    if tc.as_str() == Some("none") {
        return Some(json!({ "type": "none" }));
    }
    Some(json!({ "type": "auto" }))
}

/// Split leading system messages off as the `system` blocks and convert the
/// rest. Roles alternate: consecutive user-side messages (user text, tool
/// results, later system notes) merge into one user message, so the results
/// of parallel tool calls share a single turn.
fn convert_messages(raw: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let mut system = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut leading = true;

    for m in raw {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
        match role {
            "system" | "developer" if leading => {
                let text = text_of(m.get("content"));
                if !text.is_empty() {
                    system.push(json!({ "type": "text", "text": text }));
                }
            }
            "system" | "developer" => {
                let text = text_of(m.get("content"));
                if !text.is_empty() {
                    push_user(
                        &mut out,
                        vec![
                            json!({ "type": "text", "text": format!("<system>\n{text}\n</system>") }),
                        ],
                    );
                }
            }
            "assistant" => {
                leading = false;
                let blocks = assistant_blocks(m);
                if !blocks.is_empty() {
                    out.push(json!({ "role": "assistant", "content": blocks }));
                }
            }
            "tool" => {
                leading = false;
                let id = m.get("tool_call_id").and_then(Value::as_str).unwrap_or("");
                let content = tool_result_content(m.get("content"));
                push_user(
                    &mut out,
                    vec![json!({ "type": "tool_result", "tool_use_id": id, "content": content })],
                );
            }
            _ => {
                leading = false;
                let blocks = user_blocks(m.get("content"));
                if !blocks.is_empty() {
                    push_user(&mut out, blocks);
                }
            }
        }
    }
    (system, out)
}

/// Append blocks to the last message when it is a user message, else start
/// one. Tool results stay ahead of any text that follows them.
fn push_user(out: &mut Vec<Value>, blocks: Vec<Value>) {
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some("user") {
            if let Some(arr) = last.get_mut("content").and_then(Value::as_array_mut) {
                arr.extend(blocks);
                return;
            }
        }
    }
    out.push(json!({ "role": "user", "content": blocks }));
}

fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn user_blocks(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(s)) if !s.is_empty() => vec![json!({ "type": "text", "text": s })],
        Some(Value::Array(parts)) => parts.iter().filter_map(part_block).collect(),
        _ => Vec::new(),
    }
}

/// One OpenAI content part as a Messages block: text, or an image from a
/// data URL or a web URL. Anything else is dropped.
fn part_block(part: &Value) -> Option<Value> {
    match part.get("type").and_then(Value::as_str) {
        Some("text") => {
            let t = part.get("text")?.as_str()?;
            (!t.is_empty()).then(|| json!({ "type": "text", "text": t }))
        }
        Some("image_url") => {
            let url = part
                .get("image_url")
                .and_then(|i| i.get("url").or(Some(i)))
                .and_then(Value::as_str)?;
            image_block(url)
        }
        _ => None,
    }
}

fn image_block(url: &str) -> Option<Value> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',')?;
        let media_type = meta.strip_suffix(";base64")?;
        return Some(json!({
            "type": "image",
            "source": { "type": "base64", "media_type": media_type, "data": data }
        }));
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        return Some(json!({ "type": "image", "source": { "type": "url", "url": url } }));
    }
    None
}

fn tool_result_content(content: Option<&Value>) -> Value {
    match content {
        Some(Value::Array(parts)) => {
            let blocks: Vec<Value> = parts.iter().filter_map(part_block).collect();
            if blocks.is_empty() {
                json!("")
            } else {
                Value::Array(blocks)
            }
        }
        other => json!(text_of(other)),
    }
}

/// The assistant message's blocks: its stored content blocks when they still
/// match what it says, otherwise text and tool calls rebuilt without thinking.
fn assistant_blocks(m: &Value) -> Vec<Value> {
    let text = text_of(m.get("content"));
    let calls: Vec<&Value> = m
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();

    if let Some(stored) = stored_content(m) {
        if stored_matches(stored, &text, &calls) {
            return replayable(stored);
        }
    }

    let mut blocks = Vec::new();
    if !text.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    for call in calls {
        let f = call.get("function");
        let name = f
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let args = f
            .and_then(|f| f.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("");
        blocks.push(json!({
            "type": "tool_use",
            "id": call.get("id").and_then(Value::as_str).unwrap_or(""),
            "name": name,
            "input": parse_input(args),
        }));
    }
    blocks
}

/// A tool call's arguments as the object `input` must be. Unparseable or
/// non-object arguments become `{}`, since the API refuses anything else.
fn parse_input(args: &str) -> Value {
    match serde_json::from_str::<Value>(args) {
        Ok(v @ Value::Object(_)) => v,
        _ => json!({}),
    }
}

fn stored_content(m: &Value) -> Option<&Vec<Value>> {
    m.get("reasoning_details")?
        .as_array()?
        .iter()
        .find(|d| d.get("type").and_then(Value::as_str) == Some(CONTENT_DETAIL))?
        .get("content")?
        .as_array()
}

fn stored_matches(stored: &[Value], text: &str, calls: &[&Value]) -> bool {
    let stored_text: String = stored
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect();
    if stored_text != text {
        return false;
    }
    let stored_ids: Vec<&str> = stored
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|b| b.get("id").and_then(Value::as_str))
        .collect();
    let call_ids: Vec<&str> = calls
        .iter()
        .filter_map(|c| c.get("id").and_then(Value::as_str))
        .collect();
    stored_ids == call_ids
}

/// Stored blocks ready to send back. Thinking from before the last fallback
/// marker belongs to the model that declined; the API wants it left out, and
/// the marker kept where it was.
fn replayable(stored: &[Value]) -> Vec<Value> {
    let last_fallback = stored
        .iter()
        .rposition(|b| b.get("type").and_then(Value::as_str) == Some("fallback"));
    stored
        .iter()
        .enumerate()
        .filter(|(i, b)| {
            let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
            let thinking = kind == "thinking" || kind == "redacted_thinking";
            !(thinking && last_fallback.is_some_and(|f| *i < f))
        })
        .map(|(_, b)| b.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Response: Messages -> OpenAI
// ---------------------------------------------------------------------------

fn finish_reason_of(stop: &str) -> &'static str {
    match stop {
        "tool_use" => "tool_calls",
        "max_tokens" | "model_context_window_exceeded" => "length",
        "refusal" => "content_filter",
        _ => "stop",
    }
}

/// List prices in USD per million tokens: input, output, cache read. A cache
/// write is 1.25 times input (the five-minute cache). A model not listed
/// reports no cost. `scripts/anthropic-prices.mjs` reads and rewrites these
/// rows: a weekly workflow opens a PR when they differ from OpenRouter's list.
const PRICES: &[(&str, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0, 0.20),
    ("claude-mythos-5-2", 8.0, 40.0, 0.20),
    ("claude-fable-5-1", 10.0, 50.0, 0.25),
    ("claude-mythos-5-1", 10.0, 50.0, 0.25),
    ("claude-opus-5-6", 4.0, 20.0, 0.20),
    ("claude-sonnet-5-6", 2.0, 10.0, 0.10),
    ("claude-opus-5-5", 4.0, 20.0, 0.20),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.10),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
    ("claude-opus-4-8", 5.0, 25.0, 0.50),
    ("claude-opus-4-7", 5.0, 25.0, 0.50),
    ("claude-opus-4-6", 5.0, 25.0, 0.50),
    ("claude-opus-4-5", 5.0, 25.0, 0.50),
    ("claude-sonnet-4-6", 3.0, 15.0, 0.30),
    ("claude-haiku-4-5", 1.0, 5.0, 0.10),
    ("claude-fable-5", 10.0, 50.0, 1.0),
    ("claude-mythos-5", 10.0, 50.0, 1.0),
    ("claude-opus-5", 5.0, 25.0, 0.50),
    ("claude-sonnet-5", 2.0, 10.0, 0.20),
];

/// Claude Haiku 5.5 costs five times as much once the prompt passes this.
const HAIKU_55_TIER_TOKENS: u64 = 100_000;

/// What a call cost in USD, from its usage and the list prices of the model
/// that served it; `None` for a model the table doesn't know.
fn cost_of(model: &str, input: u64, cache_write: u64, cache_read: u64, output: u64) -> Option<f64> {
    let &(_, mut inp, mut out, mut read) = PRICES.iter().find(|(id, ..)| {
        model == *id
            || model.strip_prefix(id).is_some_and(|rest| {
                // A date (`-20251001`), not a later version (`-6`).
                rest.len() == 9
                    && rest.starts_with('-')
                    && rest[1..].chars().all(|c| c.is_ascii_digit())
            })
    })?;
    if model.starts_with("claude-haiku-5-5")
        && input + cache_write + cache_read > HAIKU_55_TIER_TOKENS
    {
        inp *= 5.0;
        out *= 5.0;
        read *= 5.0;
    }
    let per = |tokens: u64, price: f64| tokens as f64 * price / 1_000_000.0;
    Some(per(input, inp) + per(cache_write, inp * 1.25) + per(cache_read, read) + per(output, out))
}

fn usage_of(input: &Value, output_tokens: u64, model: Option<&str>) -> StreamUsage {
    let n = |k: &str| input.get(k).and_then(Value::as_u64).unwrap_or(0);
    let cache_read = n("cache_read_input_tokens");
    let cache_write = n("cache_creation_input_tokens");
    let uncached = n("input_tokens");
    let prompt = uncached + cache_write + cache_read;
    StreamUsage {
        prompt_tokens: prompt as u32,
        completion_tokens: output_tokens as u32,
        total_tokens: (prompt + output_tokens) as u32,
        prompt_tokens_details: Some(json!({ "cached_tokens": cache_read })),
        completion_tokens_details: None,
        cost: model.and_then(|m| cost_of(m, uncached, cache_write, cache_read, output_tokens)),
    }
}

/// What a refusal says, for the error the caller sees.
fn refusal_message(details: Option<&Value>) -> String {
    let category = details
        .and_then(|d| d.get("category"))
        .and_then(Value::as_str);
    let explanation = details
        .and_then(|d| d.get("explanation"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match (category, explanation) {
        (Some(c), Some(e)) => format!("The model declined to answer ({c}): {e}"),
        (Some(c), None) => format!("The model declined to answer ({c})."),
        (None, Some(e)) => format!("The model declined to answer: {e}"),
        (None, None) => "The model declined to answer.".into(),
    }
}

/// Convert a non-streaming Messages response to a chat-completions response.
/// `Err` carries a refusal's message.
pub fn to_completion_response(msg: &Value) -> Result<Value, String> {
    let stop = msg
        .get("stop_reason")
        .and_then(Value::as_str)
        .unwrap_or("end_turn");
    if stop == "refusal" {
        return Err(refusal_message(msg.get("stop_details")));
    }
    let blocks = msg
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    for b in &blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => text.push_str(b.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("thinking") => {
                reasoning.push_str(b.get("thinking").and_then(Value::as_str).unwrap_or(""))
            }
            Some("tool_use") => tool_calls.push(json!({
                "id": b.get("id").cloned().unwrap_or(json!("")),
                "type": "function",
                "function": {
                    "name": b.get("name").cloned().unwrap_or(json!("")),
                    "arguments": serde_json::to_string(b.get("input").unwrap_or(&json!({})))
                        .unwrap_or_else(|_| "{}".into()),
                }
            })),
            _ => {}
        }
    }
    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    message.insert("content".into(), json!(text));
    if !reasoning.is_empty() {
        message.insert("reasoning_content".into(), json!(reasoning));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(tool_calls));
    }
    message.insert(
        "reasoning_details".into(),
        json!([{ "type": CONTENT_DETAIL, "content": blocks }]),
    );
    let output = msg
        .get("usage")
        .and_then(|u| u.get("output_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let usage = usage_of(
        msg.get("usage").unwrap_or(&Value::Null),
        output,
        msg.get("model").and_then(Value::as_str),
    );
    Ok(json!({
        "id": msg.get("id").cloned().unwrap_or(Value::Null),
        "model": msg.get("model").cloned().unwrap_or(Value::Null),
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason_of(stop),
        }],
        "usage": serde_json::to_value(usage).unwrap_or(Value::Null),
    }))
}

/// Turns Messages stream events into [`StreamChunk`]s, one stream at a time.
#[derive(Default)]
pub struct AnthropicStream {
    requested_model: Option<String>,
    served_model: Option<String>,
    input_usage: Value,
    /// The reply's blocks by stream index, built up as they arrive.
    blocks: Vec<Value>,
    /// Partial tool input JSON, by stream index.
    tool_inputs: Vec<String>,
    /// Stream index -> the OpenAI tool-call index it was given.
    tool_index: Vec<Option<u32>>,
    next_tool: u32,
    error: Option<String>,
}

impl AnthropicStream {
    pub fn new(requested_model: Option<&str>) -> Self {
        Self {
            requested_model: requested_model.map(str::to_string),
            ..Self::default()
        }
    }

    /// The error that ended the stream (an `error` event or a refusal).
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    fn slot(&mut self, index: usize) {
        while self.blocks.len() <= index {
            self.blocks.push(Value::Null);
            self.tool_inputs.push(String::new());
            self.tool_index.push(None);
        }
    }

    /// Handle one `data:` payload.
    pub fn push(&mut self, data: &str) -> Option<StreamChunk> {
        let ev: Value = serde_json::from_str(data).ok()?;
        match ev.get("type").and_then(Value::as_str)? {
            "message_start" => {
                let msg = ev.get("message")?;
                self.input_usage = msg.get("usage").cloned().unwrap_or(Value::Null);
                self.served_model = msg.get("model").and_then(Value::as_str).map(str::to_string);
                None
            }
            "content_block_start" => {
                let index = ev.get("index")?.as_u64()? as usize;
                let block = ev.get("content_block")?.clone();
                self.slot(index);
                let chunk = if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let k = self.next_tool;
                    self.next_tool += 1;
                    self.tool_index[index] = Some(k);
                    Some(delta_chunk(StreamDelta {
                        tool_calls: Some(vec![ToolCallDelta {
                            index: Some(k),
                            id: block.get("id").and_then(Value::as_str).map(str::to_string),
                            r#type: Some("function".into()),
                            function: Some(ToolCallFunctionDelta {
                                name: block
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                arguments: Some(String::new()),
                            }),
                        }]),
                        ..StreamDelta::default()
                    }))
                } else {
                    None
                };
                self.blocks[index] = block;
                chunk
            }
            "content_block_delta" => {
                let index = ev.get("index")?.as_u64()? as usize;
                let delta = ev.get("delta")?;
                self.slot(index);
                let s = |k: &str| delta.get(k).and_then(Value::as_str).unwrap_or("");
                match delta.get("type").and_then(Value::as_str)? {
                    "text_delta" => {
                        let t = s("text");
                        append(&mut self.blocks[index], "text", t);
                        Some(delta_chunk(StreamDelta {
                            content: Some(t.to_string()),
                            ..StreamDelta::default()
                        }))
                    }
                    "thinking_delta" => {
                        let t = s("thinking");
                        append(&mut self.blocks[index], "thinking", t);
                        Some(delta_chunk(StreamDelta {
                            reasoning_content: Some(t.to_string()),
                            ..StreamDelta::default()
                        }))
                    }
                    "signature_delta" => {
                        append(&mut self.blocks[index], "signature", s("signature"));
                        None
                    }
                    "input_json_delta" => {
                        let part = s("partial_json");
                        self.tool_inputs[index].push_str(part);
                        let k = self.tool_index[index]?;
                        Some(delta_chunk(StreamDelta {
                            tool_calls: Some(vec![ToolCallDelta {
                                index: Some(k),
                                function: Some(ToolCallFunctionDelta {
                                    name: None,
                                    arguments: Some(part.to_string()),
                                }),
                                ..ToolCallDelta::default()
                            }]),
                            ..StreamDelta::default()
                        }))
                    }
                    _ => None,
                }
            }
            "content_block_stop" => {
                let index = ev.get("index")?.as_u64()? as usize;
                if self.tool_index.get(index).copied().flatten().is_some() {
                    let input = parse_input(&self.tool_inputs[index]);
                    if let Some(obj) = self.blocks[index].as_object_mut() {
                        obj.insert("input".into(), input);
                    }
                }
                None
            }
            "message_delta" => {
                let stop = ev
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn");
                if stop == "refusal" {
                    self.error = Some(refusal_message(
                        ev.get("delta").and_then(|d| d.get("stop_details")),
                    ));
                }
                let output = ev
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                // A fallback reprices usage; a final `message_delta` may
                // carry the input counts too.
                if let Some(u) = ev.get("usage").filter(|u| u.get("input_tokens").is_some()) {
                    self.input_usage = u.clone();
                }
                let blocks: Vec<Value> = self
                    .blocks
                    .iter()
                    .filter(|b| !b.is_null())
                    .cloned()
                    .collect();
                let served_by = match (&self.served_model, &self.requested_model) {
                    (Some(s), Some(r)) if s != r => Some(ServedBy {
                        provider: "Anthropic".into(),
                        model: s.clone(),
                    }),
                    _ => None,
                };
                Some(StreamChunk {
                    delta: StreamDelta {
                        reasoning_details: Some(vec![json!({
                            "type": CONTENT_DETAIL,
                            "content": blocks,
                        })]),
                        ..StreamDelta::default()
                    },
                    finish_reason: Some(finish_reason_of(stop).into()),
                    usage: Some(usage_of(
                        &self.input_usage,
                        output,
                        self.served_model
                            .as_deref()
                            .or(self.requested_model.as_deref()),
                    )),
                    served_by,
                    ..StreamChunk::default()
                })
            }
            "error" => {
                let err = ev.get("error");
                let kind = err.and_then(|e| e.get("type")).and_then(Value::as_str);
                let message = err
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("The stream ended with an error.");
                self.error = Some(match kind {
                    Some(k) => format!("{message} ({k})"),
                    None => message.to_string(),
                });
                None
            }
            _ => None,
        }
    }
}

fn delta_chunk(delta: StreamDelta) -> StreamChunk {
    StreamChunk {
        delta,
        ..StreamChunk::default()
    }
}

fn append(block: &mut Value, key: &str, text: &str) {
    let Some(obj) = block.as_object_mut() else {
        return;
    };
    match obj.get_mut(key) {
        Some(Value::String(cur)) => cur.push_str(text),
        _ => {
            obj.insert(key.into(), json!(text));
        }
    }
}

#[cfg(test)]
mod tests;
