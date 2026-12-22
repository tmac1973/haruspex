use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::*;
use crate::inference::client::{ChatRequest, InferenceClient, Wire};
use crate::inference::errors::InferenceError;
use crate::inference::CancellationToken;

fn convert(body: Value) -> Value {
    to_messages_request(&body)
}

/// A recorded Messages stream: summarized thinking with a signature, some
/// text, and two parallel tool calls whose input arrives in pieces.
const TOOL_STREAM: &[&str] = &[
    r#"{"type":"message_start","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":12,"cache_creation_input_tokens":100,"cache_read_input_tokens":900,"output_tokens":1}}}"#,
    r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
    r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Look it "}}"#,
    r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"up."}}"#,
    r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-abc"}}"#,
    r#"{"type":"content_block_stop","index":0}"#,
    r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
    r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Searching "}}"#,
    r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"now."}}"#,
    r#"{"type":"content_block_stop","index":1}"#,
    r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_a","name":"web_search","input":{}}}"#,
    r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"q\":"}}"#,
    r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"rust\"}"}}"#,
    r#"{"type":"content_block_stop","index":2}"#,
    r#"{"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"toolu_b","name":"fs_read","input":{}}}"#,
    r#"{"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.md\"}"}}"#,
    r#"{"type":"content_block_stop","index":3}"#,
    r#"{"type":"ping"}"#,
    r#"{"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":42}}"#,
    r#"{"type":"message_stop"}"#,
];

fn run_stream(events: &[&str]) -> (Vec<StreamChunk>, Option<String>) {
    let mut s = AnthropicStream::new(Some("claude-opus-5-5"));
    let chunks = events.iter().filter_map(|e| s.push(e)).collect();
    (chunks, s.take_error())
}

/// What an OpenAI-side caller makes of the chunks: the assistant message
/// it keeps in history.
fn assemble(chunks: &[StreamChunk]) -> Value {
    let mut content = String::new();
    let mut calls: Vec<(String, String, String)> = Vec::new();
    let mut details = Vec::new();
    for c in chunks {
        if let Some(t) = &c.delta.content {
            content.push_str(t);
        }
        if let Some(d) = &c.delta.reasoning_details {
            details.extend(d.iter().cloned());
        }
        for tc in c.delta.tool_calls.iter().flatten() {
            let i = tc.index.unwrap() as usize;
            if calls.len() <= i {
                calls.resize(i + 1, Default::default());
            }
            if let Some(id) = &tc.id {
                calls[i].0 = id.clone();
            }
            if let Some(f) = &tc.function {
                calls[i].1.push_str(f.name.as_deref().unwrap_or(""));
                calls[i].2.push_str(f.arguments.as_deref().unwrap_or(""));
            }
        }
    }
    json!({
        "role": "assistant",
        "content": content,
        "tool_calls": calls.iter().map(|(id, name, args)| json!({
            "id": id, "type": "function",
            "function": { "name": name, "arguments": args }
        })).collect::<Vec<_>>(),
        "reasoning_details": details,
    })
}

// --- request -----------------------------------------------------------------

#[test]
fn chat_completions_url_becomes_messages() {
    assert_eq!(
        messages_url("https://api.anthropic.com/v1/chat/completions"),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        messages_url("https://api.anthropic.com/v1/messages"),
        "https://api.anthropic.com/v1/messages"
    );
}

#[test]
fn bearer_key_moves_to_x_api_key_with_version_and_betas() {
    let mut h = HashMap::new();
    h.insert(
        "Authorization".to_string(),
        "Bearer sk-ant-test".to_string(),
    );
    h.insert("Content-Type".to_string(), "application/json".to_string());
    let out = messages_headers(&h);
    assert_eq!(
        out.get("x-api-key").map(String::as_str),
        Some("sk-ant-test")
    );
    assert!(!out.keys().any(|k| k.eq_ignore_ascii_case("authorization")));
    assert_eq!(
        out.get("anthropic-version").map(String::as_str),
        Some(ANTHROPIC_VERSION)
    );
    let betas = out.get("anthropic-beta").unwrap();
    assert!(betas.contains("server-side-fallback-2026-07-01"));
    assert!(betas.contains("thinking-binding-controls-2026-08-01"));
    assert_eq!(
        out.get("Content-Type").map(String::as_str),
        Some("application/json")
    );
}

#[test]
fn leading_system_messages_become_the_system_prompt() {
    let out = convert(json!({
        "model": "claude-opus-5-5",
        "messages": [
            { "role": "system", "content": "You are Haruspex." },
            { "role": "system", "content": "Today is Sunday." },
            { "role": "user", "content": "Hi" }
        ]
    }));
    assert_eq!(
        out["system"],
        json!([
            { "type": "text", "text": "You are Haruspex." },
            { "type": "text", "text": "Today is Sunday." }
        ])
    );
    assert_eq!(
        out["messages"],
        json!([{ "role": "user", "content": [{ "type": "text", "text": "Hi" }] }])
    );
}

#[test]
fn parallel_tool_results_and_a_later_note_share_one_user_turn() {
    let out = convert(json!({
        "model": "claude-opus-5-5",
        "messages": [
            { "role": "user", "content": "Find it" },
            { "role": "assistant", "content": "", "tool_calls": [
                { "id": "t1", "type": "function", "function": { "name": "a", "arguments": "{\"x\":1}" } },
                { "id": "t2", "type": "function", "function": { "name": "b", "arguments": "not json" } }
            ]},
            { "role": "tool", "tool_call_id": "t1", "content": "one" },
            { "role": "tool", "tool_call_id": "t2", "content": "two" },
            { "role": "system", "content": "Two rounds left." }
        ]
    }));
    let msgs = out["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(
        msgs[1]["content"],
        json!([
            { "type": "tool_use", "id": "t1", "name": "a", "input": { "x": 1 } },
            { "type": "tool_use", "id": "t2", "name": "b", "input": {} }
        ])
    );
    assert_eq!(msgs[2]["role"], "user");
    assert_eq!(
        msgs[2]["content"],
        json!([
            { "type": "tool_result", "tool_use_id": "t1", "content": "one" },
            { "type": "tool_result", "tool_use_id": "t2", "content": "two" },
            { "type": "text", "text": "<system>\nTwo rounds left.\n</system>" }
        ])
    );
}

#[test]
fn images_become_base64_or_url_blocks() {
    let out = convert(json!({
        "model": "claude-opus-5-5",
        "messages": [{ "role": "user", "content": [
            { "type": "text", "text": "What is this?" },
            { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } },
            { "type": "image_url", "image_url": { "url": "https://example.com/a.jpg" } },
            { "type": "image_url", "image_url": { "url": "haruspex-image://localhost/x" } }
        ]}]
    }));
    assert_eq!(
        out["messages"][0]["content"],
        json!([
            { "type": "text", "text": "What is this?" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAAA" } },
            { "type": "image", "source": { "type": "url", "url": "https://example.com/a.jpg" } }
        ])
    );
}

#[test]
fn tools_convert_and_forced_choice_becomes_auto() {
    let tools = json!([{ "type": "function", "function": {
        "name": "submit", "description": "Hand in results",
        "parameters": { "type": "object", "properties": { "x": { "type": "string" } } }
    }}]);
    let forced = convert(json!({
        "model": "claude-opus-5-5", "messages": [], "tools": tools,
        "tool_choice": { "type": "function", "function": { "name": "submit" } }
    }));
    assert_eq!(
        forced["tools"],
        json!([{ "name": "submit", "description": "Hand in results",
            "input_schema": { "type": "object", "properties": { "x": { "type": "string" } } } }])
    );
    assert_eq!(forced["tool_choice"], json!({ "type": "auto" }));
    let required =
        convert(json!({ "model": "m", "messages": [], "tools": tools, "tool_choice": "required" }));
    assert_eq!(required["tool_choice"], json!({ "type": "auto" }));
    let none =
        convert(json!({ "model": "m", "messages": [], "tools": tools, "tool_choice": "none" }));
    assert_eq!(none["tool_choice"], json!({ "type": "none" }));
    let no_tools = convert(json!({ "model": "m", "messages": [], "tool_choice": "auto" }));
    assert!(no_tools.get("tools").is_none() && no_tools.get("tool_choice").is_none());
}

#[test]
fn sampling_is_dropped_and_caching_thinking_and_fallbacks_are_set() {
    let out = convert(json!({
        "model": "claude-opus-5-5", "messages": [], "stream": true,
        "stream_options": { "include_usage": true },
        "max_tokens": 4096, "temperature": 0.6, "top_p": 0.95, "top_k": 20,
        "min_p": 0.0, "presence_penalty": 1.5,
        "reasoning": { "effort": "high" }
    }));
    for k in [
        "temperature",
        "top_p",
        "top_k",
        "min_p",
        "presence_penalty",
        "stream_options",
        "reasoning",
    ] {
        assert!(out.get(k).is_none(), "{k} should not be sent");
    }
    assert_eq!(out["max_tokens"], 4096);
    assert_eq!(out["stream"], true);
    assert_eq!(out["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(out["thinking"]["type"], "adaptive");
    assert_eq!(out["thinking"]["display"], "summarized");
    assert_eq!(
        out["thinking"]["block_binding"]["prefix_mismatch_behavior"],
        "drop_block"
    );
    assert_eq!(out["output_config"], json!({ "effort": "high" }));
    assert_eq!(out["fallbacks"], "default");
    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        let out = convert(json!({ "model": model, "messages": [] }));
        assert_eq!(out["fallbacks"], "default", "{model}");
    }
}

#[test]
fn effort_follows_the_reasoning_switch() {
    let off = convert(json!({ "model": "claude-sonnet-5-5", "messages": [],
        "chat_template_kwargs": { "enable_thinking": false } }));
    assert_eq!(off["output_config"]["effort"], "low");
    let minimal = convert(json!({ "model": "claude-sonnet-5-5", "messages": [],
        "reasoning": { "effort": "minimal" } }));
    assert_eq!(minimal["output_config"]["effort"], "low");
    let unset = convert(json!({ "model": "claude-sonnet-5-5", "messages": [] }));
    assert!(unset.get("output_config").is_none());
}

#[test]
fn older_models_get_no_thinking_and_haiku_no_fallbacks() {
    let legacy = convert(json!({ "model": "claude-haiku-4-5", "messages": [],
        "reasoning": { "effort": "high" } }));
    assert!(legacy.get("thinking").is_none());
    assert!(legacy.get("output_config").is_none());
    assert!(legacy.get("fallbacks").is_none());
    let haiku = convert(json!({ "model": "claude-haiku-5-5", "messages": [] }));
    assert_eq!(haiku["thinking"]["type"], "adaptive");
    assert!(haiku.get("fallbacks").is_none());
}

#[test]
fn max_tokens_stays_within_what_the_model_accepts() {
    let sent = |model: &str, max: u64| {
        convert(json!({ "model": model, "messages": [], "max_tokens": max }))["max_tokens"].clone()
    };
    assert_eq!(sent("claude-haiku-4-5", 65_536), 64_000);
    assert_eq!(sent("claude-opus-5-6", 65_536), 65_536);
    assert_eq!(sent("claude-opus-5-6", 200_000), 128_000);
}

#[test]
fn max_tokens_defaults_when_absent() {
    assert_eq!(
        convert(json!({ "model": "m", "messages": [] }))["max_tokens"],
        16_000
    );
}

// --- stream ------------------------------------------------------------------

#[test]
fn stream_yields_reasoning_text_tool_calls_and_usage() {
    let (chunks, err) = run_stream(TOOL_STREAM);
    assert!(err.is_none());
    let reasoning: String = chunks
        .iter()
        .filter_map(|c| c.delta.reasoning_content.as_deref())
        .collect();
    assert_eq!(reasoning, "Look it up.");
    let msg = assemble(&chunks);
    assert_eq!(msg["content"], "Searching now.");
    assert_eq!(
        msg["tool_calls"],
        json!([
            { "id": "toolu_a", "type": "function", "function": { "name": "web_search", "arguments": "{\"q\":\"rust\"}" } },
            { "id": "toolu_b", "type": "function", "function": { "name": "fs_read", "arguments": "{\"path\":\"a.md\"}" } }
        ])
    );
    let last = chunks.last().unwrap();
    assert_eq!(last.finish_reason.as_deref(), Some("tool_calls"));
    let usage = last.usage.as_ref().unwrap();
    assert_eq!(usage.prompt_tokens, 1012);
    assert_eq!(usage.completion_tokens, 42);
    assert_eq!(usage.total_tokens, 1054);
    assert_eq!(
        usage.prompt_tokens_details,
        Some(json!({ "cached_tokens": 900 }))
    );
    assert!(last.served_by.is_none());
}

#[test]
fn stream_keeps_the_exact_blocks_for_the_next_request() {
    let (chunks, _) = run_stream(TOOL_STREAM);
    let msg = assemble(&chunks);
    assert_eq!(
        msg["reasoning_details"],
        json!([{ "type": CONTENT_DETAIL, "content": [
            { "type": "thinking", "thinking": "Look it up.", "signature": "sig-abc" },
            { "type": "text", "text": "Searching now." },
            { "type": "tool_use", "id": "toolu_a", "name": "web_search", "input": { "q": "rust" } },
            { "type": "tool_use", "id": "toolu_b", "name": "fs_read", "input": { "path": "a.md" } }
        ]}])
    );
}

#[test]
fn an_unchanged_reply_is_replayed_byte_for_byte() {
    let (chunks, _) = run_stream(TOOL_STREAM);
    let assistant = assemble(&chunks);
    let stored = assistant["reasoning_details"][0]["content"].clone();
    let out = convert(json!({ "model": "claude-opus-5-5", "messages": [
        { "role": "user", "content": "Find it" },
        assistant,
        { "role": "tool", "tool_call_id": "toolu_a", "content": "r1" },
        { "role": "tool", "tool_call_id": "toolu_b", "content": "r2" }
    ]}));
    assert_eq!(out["messages"][1]["content"], stored);
}

#[test]
fn an_edited_reply_is_rebuilt_without_its_thinking() {
    let (chunks, _) = run_stream(TOOL_STREAM);
    let mut assistant = assemble(&chunks);
    assistant["content"] = json!("Searching now. [trimmed]");
    let out = convert(json!({ "model": "claude-opus-5-5", "messages": [
        { "role": "user", "content": "Find it" }, assistant
    ]}));
    let blocks = out["messages"][1]["content"].as_array().unwrap();
    assert!(blocks.iter().all(|b| b["type"] != "thinking"));
    assert_eq!(
        blocks[0],
        json!({ "type": "text", "text": "Searching now. [trimmed]" })
    );
    assert_eq!(blocks.len(), 3);
}

#[test]
fn thinking_before_a_fallback_marker_is_left_out_of_the_replay() {
    let stored = json!([
        { "type": "thinking", "thinking": "", "signature": "declined" },
        { "type": "text", "text": "Part one. " },
        { "type": "fallback", "from": { "model": "claude-opus-5-5" }, "to": { "model": "claude-opus-4-8" } },
        { "type": "thinking", "thinking": "", "signature": "kept" },
        { "type": "text", "text": "Part two." }
    ]);
    let out = convert(json!({ "model": "claude-opus-5-5", "messages": [
        { "role": "user", "content": "Go" },
        { "role": "assistant", "content": "Part one. Part two.",
          "reasoning_details": [{ "type": CONTENT_DETAIL, "content": stored }] }
    ]}));
    let blocks = out["messages"][1]["content"].as_array().unwrap();
    let kinds: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["text", "fallback", "thinking", "text"]);
    assert_eq!(blocks[2]["signature"], "kept");
}

#[test]
fn a_model_switch_is_reported_as_served_by() {
    let mut s = AnthropicStream::new(Some("claude-opus-5-5"));
    s.push(r#"{"type":"message_start","message":{"model":"claude-opus-4-8","usage":{"input_tokens":3}}}"#);
    let last = s
        .push(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#)
        .unwrap();
    assert_eq!(last.finish_reason.as_deref(), Some("stop"));
    assert_eq!(last.served_by.unwrap().model, "claude-opus-4-8");
}

#[test]
fn a_refusal_ends_the_stream_with_its_category() {
    let (chunks, err) = run_stream(&[
        r#"{"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":3}}}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber","explanation":null}},"usage":{"output_tokens":0}}"#,
    ]);
    assert_eq!(
        chunks.last().unwrap().finish_reason.as_deref(),
        Some("content_filter")
    );
    assert_eq!(
        err.as_deref(),
        Some("The model declined to answer (cyber).")
    );
}

#[test]
fn an_error_event_ends_the_stream() {
    let (_, err) = run_stream(&[
        r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
    ]);
    assert_eq!(err.as_deref(), Some("Overloaded (overloaded_error)"));
}

#[test]
fn cost_follows_the_model_that_served_and_unknown_models_report_none() {
    assert_eq!(cost_of("claude-sonnet-5-5", 1_000_000, 0, 0, 0), Some(2.0));
    // A dated id prices as its model; a longer id is not mistaken for a shorter one.
    assert_eq!(
        cost_of("claude-haiku-4-5-20251001", 0, 0, 0, 1_000_000),
        Some(5.0)
    );
    assert_eq!(cost_of("claude-opus-5-5", 0, 0, 0, 1_000_000), Some(20.0));
    assert_eq!(cost_of("claude-opus-5", 0, 0, 0, 1_000_000), Some(25.0));
    // Input, cache write, cache read and output each at their own rate.
    let m = 1_000_000;
    let opus = cost_of("claude-opus-5-6", m, m, m, m).unwrap();
    assert!((opus - 29.2).abs() < 1e-9, "{opus}");
    let sonnet = cost_of("claude-sonnet-5-6", m, m, m, m).unwrap();
    assert!((sonnet - 14.6).abs() < 1e-9, "{sonnet}");
    // Haiku 5.5 past 100K prompt tokens costs five times as much.
    assert_eq!(cost_of("claude-haiku-5-5", 100_000, 0, 0, 0), Some(0.01));
    assert_eq!(cost_of("claude-haiku-5-5", 200_000, 0, 0, 0), Some(0.1));
    assert_eq!(cost_of("claude-future-9", 1, 0, 0, 1), None);
    // A later version is not its predecessor with a date.
    assert_eq!(cost_of("claude-opus-5-99", 1, 0, 0, 1), None);

    let mut s = AnthropicStream::new(Some("claude-opus-5-5"));
    s.push(r#"{"type":"message_start","message":{"model":"claude-opus-4-8","usage":{"input_tokens":1000000}}}"#);
    let last = s
        .push(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":0}}"#)
        .unwrap();
    assert_eq!(last.usage.unwrap().cost, Some(5.0));
}

// --- non-streaming -------------------------------------------------------------

#[test]
fn a_whole_response_converts_to_a_completion() {
    let out = to_completion_response(&json!({
        "id": "msg_9", "model": "claude-opus-5-5", "stop_reason": "end_turn",
        "content": [
            { "type": "thinking", "thinking": "Hmm.", "signature": "s" },
            { "type": "text", "text": "Paris." }
        ],
        "usage": { "input_tokens": 5, "output_tokens": 2 }
    }))
    .unwrap();
    let choice = &out["choices"][0];
    assert_eq!(choice["finish_reason"], "stop");
    assert_eq!(choice["message"]["content"], "Paris.");
    assert_eq!(choice["message"]["reasoning_content"], "Hmm.");
    assert_eq!(
        choice["message"]["reasoning_details"][0]["type"],
        CONTENT_DETAIL
    );
    assert_eq!(out["usage"]["prompt_tokens"], 5);
    assert_eq!(out["usage"]["completion_tokens"], 2);

    let refused = to_completion_response(&json!({
        "stop_reason": "refusal", "content": [],
        "stop_details": { "category": "bio", "explanation": "Not this." }
    }));
    assert_eq!(
        refused.unwrap_err(),
        "The model declined to answer (bio): Not this."
    );
}

// --- through the client ---------------------------------------------------------

type Seen = Arc<Mutex<Option<(HeaderMap, Value)>>>;

async fn spawn_messages_server(reply: &'static str, seen: Seen) -> String {
    let app = Router::new().route(
        "/v1/messages",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let seen = seen.clone();
            async move {
                *seen.lock().unwrap() = Some((headers, body));
                (
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    reply,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/v1/chat/completions")
}

fn request(url: String) -> ChatRequest {
    let mut headers = HashMap::new();
    headers.insert("Authorization".into(), "Bearer sk-ant-secret-123".into());
    ChatRequest {
        url,
        headers,
        body: json!({
            "model": "claude-opus-5-5", "stream": true, "max_tokens": 100,
            "temperature": 0.7,
            "messages": [{ "role": "system", "content": "Be brief." }, { "role": "user", "content": "Hi" }]
        }),
        model: Some("claude-opus-5-5".into()),
        tls_mode: None,
        max_retries: Some(0),
        wire: Wire::Anthropic,
    }
}

#[tokio::test]
async fn the_client_speaks_messages_when_asked() {
    let reply = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":7}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello.\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let seen: Seen = Arc::default();
    let url = spawn_messages_server(reply, seen.clone()).await;
    let mut chunks = Vec::new();
    InferenceClient::default()
        .chat_completion_stream(&request(url), CancellationToken::new(), |c| chunks.push(c))
        .await
        .unwrap();

    let text: String = chunks
        .iter()
        .filter_map(|c| c.delta.content.as_deref())
        .collect();
    assert_eq!(text, "Hello.");
    assert_eq!(
        chunks.last().unwrap().finish_reason.as_deref(),
        Some("stop")
    );

    let (headers, body) = seen.lock().unwrap().take().unwrap();
    assert_eq!(headers["x-api-key"], "sk-ant-secret-123");
    assert!(headers.get("authorization").is_none());
    assert_eq!(headers["anthropic-version"], ANTHROPIC_VERSION);
    assert_eq!(
        body["system"],
        json!([{ "type": "text", "text": "Be brief." }])
    );
    assert!(body.get("temperature").is_none());
}

#[tokio::test]
async fn a_refusal_through_the_client_is_an_error() {
    let reply = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":7}}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\",\"stop_details\":{\"category\":null}},\"usage\":{\"output_tokens\":0}}\n\n",
    );
    let url = spawn_messages_server(reply, Arc::default()).await;
    let err = InferenceClient::default()
        .chat_completion_stream(&request(url), CancellationToken::new(), |_| {})
        .await
        .unwrap_err();
    assert_eq!(
        err,
        InferenceError::InvalidResponse {
            message: "The model declined to answer.".into()
        }
    );
}
