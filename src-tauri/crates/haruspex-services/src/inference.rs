//! Remote inference server discovery + probing.
//!
//! Haruspex defaults to running a local llama-server sidecar and talking
//! to it over OpenAI-compat on port 8765. This module adds an optional
//! "point at an external inference server" path so users who already
//! run LM Studio / Lemonade / Ollama / their own llama.cpp deployment /
//! llama-toolchest don't have to duplicate their model into Haruspex's
//! managed directory.
//!
//! The Anthropic API is told by its host too (`try_anthropic`): it speaks
//! the Messages API, not chat completions, and lists its models with their
//! context size, vision and effort levels.
//!
//! Amazon Bedrock is told by its host and handled apart (`try_bedrock`): its
//! OpenAI-compatible endpoint has chat completions and no model list, so the
//! list comes from Bedrock's own API in the same Region.
//!
//! For every other server the probe walks five detection strategies in order
//! from most-informative to least:
//!
//!   1. **llama-toolchest** — `GET /api/service/status` confirms the
//!      management layer, then a single `GET /api/service/loaded-models`
//!      yields rich per-model metadata inline under a `capabilities`
//!      object: per-request context size, vision, tool support, parallel
//!      slot count, reasoning-mode toggle, and recommended sampling.
//!      Toolchest tracks loaded-vs-unloaded state explicitly so the UI
//!      can surface a "load this model" affordance when the user picks an
//!      unloaded entry.
//!   2. **stock llama-server** — `GET /props` is a llama.cpp-specific
//!      endpoint exposing `n_ctx` and `modalities`. We use it for the
//!      default context size and whether the model reads images (only with
//!      a projector), then fall through to `/v1/models` for the model list.
//!   3. **generic OpenAI-compat** — `GET /v1/models` covers LM Studio,
//!      Lemonade, vLLM, TGI, llamafile, and Ollama's OpenAI-compat
//!      endpoint. Returns a flat model list with no capability metadata;
//!      the UI falls back to manual entry for context size and a vision
//!      override checkbox.
//!   4. **Ollama native** — `GET /api/tags` for the rare case where
//!      Ollama's OpenAI-compat endpoint is disabled. We'll still route
//!      chat completions through its OpenAI-compat path at
//!      `/v1/chat/completions` since that's universally available.
//!   5. **chat completions only** — a server with no model list at all.
//!      An empty
//!      `POST /v1/chat/completions` that comes back as an OpenAI error
//!      shows the endpoint is there; the user types the model ID.
//!
//! Normalized output: regardless of which path hit, the probe returns a
//! `ProbeResult` with a `BackendKind` enum + a `Vec<NormalizedModel>` so
//! the frontend only needs to understand one shape.

use serde::Serialize;
use std::time::Duration;

/// Per-probe HTTP timeout. Kept tight so a fully-unreachable host doesn't
/// make the user wait 30+ seconds for the full detection chain to fail.
/// A TCP connection refused trips sub-second; only slow/misbehaving hosts
/// hit the full timeout.
const PROBE_TIMEOUT: Duration = Duration::from_secs(6);

/// Which backend detection path matched for this probe. Shapes the
/// frontend's expectations around what metadata is available and whether
/// the user needs to enter context size / vision manually.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    /// Rich metadata via llama-toolchest management API.
    LlamaToolchest,
    /// Stock llama.cpp llama-server — has `/props` but no per-model info.
    LlamaServer,
    /// Anything else that speaks `GET /v1/models`, or that only answers
    /// `/v1/chat/completions` (then with no models listed).
    #[serde(rename = "openai-compat")]
    OpenAiCompat,
    /// Ollama when its OpenAI-compat endpoint is disabled (uncommon).
    Ollama,
    /// Amazon Bedrock's `bedrock-runtime` endpoint: OpenAI chat completions,
    /// with the model list read from Bedrock's own API.
    Bedrock,
    /// The Anthropic API (`api.anthropic.com`), spoken through core's
    /// Messages API adapter.
    Anthropic,
}

/// Recommended sampling parameters for a model. Every field is optional —
/// the backend only fills in what its model card / config actually
/// specifies, and the client falls back to its own defaults for the rest.
/// Only llama-toolchest populates these today.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SamplingParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
}

/// A named sampling preset (e.g. "thinking", "non-thinking",
/// "thinking-coding") — the params plus a stable `name` the client keys
/// on and a human `label`. The params are flattened so the wire shape is
/// unchanged: `{name, label?, temperature?, top_p?, top_k?,
/// presence_penalty?}`.
#[derive(Clone, Debug, Serialize)]
pub struct SamplingPreset {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(flatten)]
    pub params: SamplingParams,
}

/// A model's recommended sampling: a resolved `default` plus the named
/// presets the client can pick between based on thinking / code context.
/// `source` records where the recommendation came from (e.g. "readme",
/// "generation_config.json") for display.
#[derive(Clone, Debug, Serialize)]
pub struct SamplingCaps {
    pub default: SamplingParams,
    pub presets: Vec<SamplingPreset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// How a model exposes its reasoning / "thinking" mode. `toggle` names the
/// mechanism — `"chat_template_kwargs"` (Qwen-style `enable_thinking`),
/// `"reasoning_effort"`, or `"none"` — and `kwarg` is the exact key name
/// when the mechanism is chat_template_kwargs.
#[derive(Clone, Debug, Serialize)]
pub struct ReasoningCaps {
    pub supported: bool,
    pub default_enabled: bool,
    pub toggle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kwarg: Option<String>,
    /// The effort levels this model's template accepts, when the server
    /// enumerates them. `None` means the server named a mechanism without
    /// saying what it takes — the client must not guess a vocabulary, because
    /// an unrecognized level is a raised template exception (a 500 for the
    /// whole request), not a degraded response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_levels: Option<Vec<String>>,
    /// What the model does when no effort is sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

/// One model entry from a probe, normalized across all backend shapes.
/// `context_size` and `vision_supported` are best-effort — `None` means
/// the backend didn't expose that metadata and the UI will ask the user
/// to fill it in manually. The richer `parallel` / `reasoning` / `sampling`
/// fields are only ever populated by llama-toolchest; every other backend
/// leaves them `None` and the client falls back to its built-in behavior.
#[derive(Clone, Debug, Serialize)]
pub struct NormalizedModel {
    pub id: String,
    pub display_name: String,
    pub context_size: Option<u32>,
    pub vision_supported: Option<bool>,
    /// Only meaningful for llama-toolchest, which distinguishes loaded
    /// from unloaded models. Other backends either list a model (meaning
    /// it's usable) or don't; for them this stays `None`.
    pub loaded: Option<bool>,
    /// Parallel sequence slots the server runs this model with. `>1` means
    /// the KV cache (and thus `context_size`, which already reflects the
    /// per-request share) is split across concurrent requests.
    pub parallel: Option<u32>,
    pub reasoning: Option<ReasoningCaps>,
    pub sampling: Option<SamplingCaps>,
}

/// Complete probe outcome for the frontend. Everything the Settings page
/// needs to populate its form and dropdown lives here.
#[derive(Clone, Debug, Serialize)]
pub struct ProbeResult {
    /// The normalized base URL the probe succeeded against. May differ
    /// from what the user typed (trailing slash / `/v1` suffix stripped).
    pub base_url: String,
    pub kind: BackendKind,
    pub models: Vec<NormalizedModel>,
    /// Backend-reported default context window size, when detectable.
    /// llama-server: `/props.n_ctx`. llama-toolchest: the context of the
    /// first loaded model. OpenAI-compat: the size its models report, when
    /// they all report the same one. Ollama: `None`.
    pub default_context_size: Option<u32>,
    /// Short human-readable note for the UI — e.g. "llama-toolchest
    /// (2 models loaded)" or "OpenAI-compatible (4 models available)".
    pub notes: String,
    /// The inference engine behind a toolchest management API, as its
    /// `/api/service/status` names it (`"vllm"`, `"llama.cpp"`): the same
    /// API fronts llama-toolchest and vllm-toolchest. `None` for every
    /// other backend, and for a toolchest that doesn't say.
    pub engine: Option<String>,
}

/// The `engine` a toolchest status names, trimmed and kept short; `None`
/// when it is missing, empty or not a string.
fn status_engine(status: &serde_json::Value) -> Option<String> {
    let engine = status.get("engine")?.as_str()?.trim();
    (!engine.is_empty()).then(|| engine.chars().take(32).collect())
}

/// Normalize a user-entered base URL to a "service root" that downstream
/// code can append paths onto. Strips trailing slashes and a trailing
/// `/v1` segment if present, so the caller can build either management
/// endpoints (`{root}/api/service/status`) or OpenAI-compat endpoints
/// (`{root}/v1/chat/completions`) without worrying about how the user
/// typed it.
///
/// Accepts:
///   - `http://host:port`
///   - `http://host:port/`
///   - `https://host/v1`
///   - `https://host/v1/`
///   - `https://host/custom/path`   (kept as-is minus trailing slash)
///
/// Rejects: empty strings, non-HTTP schemes, unparseable URLs.
pub fn normalize_base_url(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("URL is empty".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("Invalid URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => {}
        scheme => return Err(format!("Unsupported URL scheme: {}", scheme)),
    }
    // Reject URLs with no host at all — e.g. `http:///path`.
    if parsed.host().is_none() {
        return Err("URL is missing a host".to_string());
    }

    let mut as_str = parsed.as_str().trim_end_matches('/').to_string();
    // Strip a trailing `/v1` segment — users often enter the OpenAI-compat
    // base URL directly, but our detection chain needs the service root
    // to hit management endpoints at `/api/...` or `/props`.
    if let Some(stripped) = as_str.strip_suffix("/v1") {
        as_str = stripped.to_string();
    }
    // And trim any slash the suffix strip exposed.
    let as_str = as_str.trim_end_matches('/').to_string();
    Ok(as_str)
}

/// Attach an `Authorization: Bearer {key}` header to a request builder if
/// `api_key` is set and non-empty. Self-hosted servers typically run
/// without auth; cloud providers require it. Blank means skip it.
fn attach_auth(req: reqwest::RequestBuilder, api_key: Option<&str>) -> reqwest::RequestBuilder {
    match api_key {
        Some(key) if !key.trim().is_empty() => {
            req.header("Authorization", format!("Bearer {}", key.trim()))
        }
        _ => req,
    }
}

/// GET a URL and parse the body as JSON, returning `None` on any failure
/// (connection error, non-2xx status, invalid JSON). Used throughout the
/// probe paths so individual endpoint failures degrade gracefully — if
/// /api/models/ happens to return 500 we still show the user whatever
/// we learned from /api/service/loaded-models.
async fn fetch_json(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
) -> Option<serde_json::Value> {
    let resp = attach_auth(client.get(url), api_key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<serde_json::Value>().await.ok()
}

/// Main entry point: walk the detection chain and return the richest
/// backend that responds successfully.
pub async fn probe_inference_server(
    base_url: String,
    api_key: Option<String>,
) -> Result<ProbeResult, String> {
    let normalized = normalize_base_url(&base_url)?;
    let client = crate::sidecar_util::http_client(PROBE_TIMEOUT);
    let api_key_ref = api_key.as_deref();

    if haruspex_core::inference::is_anthropic_url(&normalized) {
        let key = api_key_ref.map(str::trim).filter(|k| !k.is_empty());
        let Some(key) = key else {
            return Err(ANTHROPIC_NEEDS_KEY.to_string());
        };
        return try_anthropic(&client, &normalized, key).await;
    }

    if let Some(bedrock) = bedrock_endpoint(&normalized) {
        // Bedrock has no anonymous access: say so before any request.
        let key = api_key_ref.map(str::trim).filter(|k| !k.is_empty());
        let Some(key) = key else {
            return Err(BEDROCK_NEEDS_KEY.to_string());
        };
        return try_bedrock(&client, &bedrock, key).await;
    }

    if let Some(result) = try_llama_toolchest(&client, &normalized, api_key_ref).await {
        return Ok(result);
    }
    if let Some(result) = try_llama_server(&client, &normalized, api_key_ref).await {
        return Ok(result);
    }
    if let Some(result) = try_openai_compat(&client, &normalized, api_key_ref).await {
        return Ok(result);
    }
    if let Some(result) = try_ollama_native(&client, &normalized, api_key_ref).await {
        return Ok(result);
    }
    // A model list that is there and refuses us is a key problem, and says so:
    // "couldn't detect" would send the user looking at the URL.
    if let Some(status) = models_refusal(&client, &normalized, api_key_ref).await {
        return Err(refusal_message(&normalized, status, api_key_ref));
    }
    if let Some(result) = try_chat_completions_only(&client, &normalized, api_key_ref).await {
        return Ok(result);
    }

    Err(format!(
        "Couldn't detect a supported inference server at {}. Tried: llama-toolchest (/api/service/status), llama-server (/props), OpenAI-compat (/v1/models, /v1/chat/completions), Ollama (/api/tags). Check that the URL is correct and the server is reachable.",
        normalized
    ))
}

// ---------------------------------------------------------------------
// Detection strategies
// ---------------------------------------------------------------------

async fn try_llama_toolchest(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<ProbeResult> {
    // Step 1: confirm it's toolchest by hitting the management status.
    let status_url = format!("{}/api/service/status", base);
    let status_resp = attach_auth(client.get(&status_url), api_key)
        .send()
        .await
        .ok()?;
    if !status_resp.status().is_success() {
        return None;
    }
    // Which engine it fronts, when it says; an unreadable body is no reason
    // to doubt it is a toolchest.
    let engine = status_resp
        .json::<serde_json::Value>()
        .await
        .ok()
        .as_ref()
        .and_then(status_engine);

    // Step 2: pull the router-facing list. This enumerates exactly the
    // models /v1/chat/completions will serve — every enabled model, with
    // its current VRAM-load state and an inline `capabilities` block.
    // Disabled-but-downloaded models are intentionally excluded; managing
    // enable/disable is the job of the toolchest UI, not haruspex. One
    // round-trip yields everything — no per-model /info fan-out.
    let loaded_url = format!("{}/api/service/loaded-models", base);
    let loaded_json = fetch_json(client, &loaded_url, api_key).await?;
    let loaded = parse_toolchest_model_list(&loaded_json);
    let total = loaded.len();

    let mut models: Vec<NormalizedModel> = Vec::new();
    let mut default_context_size: Option<u32> = None;
    let mut first_context_size: Option<u32> = None;
    let mut loaded_count = 0usize;
    for entry in loaded {
        if entry.loaded {
            loaded_count += 1;
        }
        // The per-request context (capabilities.context_per_request) is the
        // value that matters for compaction. Prefer the first *loaded*
        // model's as the deck-wide default; fall back to the first model of
        // any state when nothing is loaded yet.
        if first_context_size.is_none() {
            first_context_size = entry.caps.context_size;
        }
        if default_context_size.is_none() && entry.loaded {
            default_context_size = entry.caps.context_size;
        }
        models.push(NormalizedModel {
            id: entry.id,
            display_name: entry.name,
            context_size: entry.caps.context_size,
            vision_supported: entry.caps.vision,
            loaded: Some(entry.loaded),
            parallel: entry.caps.parallel,
            reasoning: entry.caps.reasoning,
            sampling: entry.caps.sampling,
        });
    }
    if default_context_size.is_none() {
        default_context_size = first_context_size;
    }

    Some(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::LlamaToolchest,
        models,
        default_context_size,
        engine,
        notes: format!("toolchest ({} loaded of {} enabled)", loaded_count, total),
    })
}

async fn try_llama_server(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<ProbeResult> {
    // `/props` is the llama.cpp-specific endpoint. A 200 here plus a
    // parseable JSON body with `n_ctx` confirms we're talking to stock
    // llama-server (or something pretending to be it well enough that
    // the ctx-size read is still meaningful).
    let props_url = format!("{}/props", base);
    let props = fetch_json(client, &props_url, api_key).await?;
    let n_ctx = props
        .get("default_generation_settings")
        .and_then(|v| v.get("n_ctx"))
        .and_then(|v| v.as_u64())
        .or_else(|| props.get("n_ctx").and_then(|v| v.as_u64()))
        .map(|v| v as u32);

    // For the model list fall through to OpenAI-compat /v1/models which
    // llama-server also serves.
    let models_url = format!("{}/v1/models", base);
    let models_json = fetch_json(client, &models_url, api_key).await?;
    let listed = parse_openai_model_list(&models_json);
    // `/props` describes the one model a plain llama-server runs; a router
    // listing several says nothing about each, so it is left to the user.
    let vision = if listed.len() == 1 {
        props_vision(&props)
    } else {
        None
    };

    // `n_ctx` is what the running server was started with, so it wins over
    // anything the model list says.
    let models: Vec<NormalizedModel> = listed
        .into_iter()
        .map(|m| NormalizedModel {
            display_name: m.id.clone(),
            context_size: n_ctx.or(m.context_size),
            id: m.id,
            vision_supported: vision,
            loaded: None,
            parallel: None,
            reasoning: None,
            sampling: None,
        })
        .collect();

    let notes = format!(
        "llama-server ({} model{}{})",
        models.len(),
        if models.len() == 1 { "" } else { "s" },
        n_ctx.map(|n| format!(", n_ctx={}", n)).unwrap_or_default()
    );

    Some(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::LlamaServer,
        engine: None,
        models,
        default_context_size: n_ctx,
        notes,
    })
}

/// Whether a llama-server reads images: `/props`' `modalities.vision`, which
/// is true only when it was started with a projector (`--mmproj`). `None`
/// from a build too old to report it.
fn props_vision(props: &serde_json::Value) -> Option<bool> {
    props.get("modalities")?.get("vision")?.as_bool()
}

async fn try_openai_compat(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<ProbeResult> {
    let url = format!("{}/v1/models", base);
    let json = fetch_json(client, &url, api_key).await?;
    let listed = parse_openai_model_list(&json);
    if listed.is_empty() {
        return None;
    }
    let default_context_size = shared_context_size(&listed);
    let models: Vec<NormalizedModel> = listed
        .into_iter()
        .map(|m| NormalizedModel {
            display_name: m.id.clone(),
            context_size: m.context_size,
            id: m.id,
            vision_supported: None,
            loaded: None,
            parallel: None,
            reasoning: None,
            sampling: None,
        })
        .collect();
    let notes = format!(
        "OpenAI-compatible ({} model{})",
        models.len(),
        if models.len() == 1 { "" } else { "s" }
    );
    Some(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::OpenAiCompat,
        engine: None,
        models,
        default_context_size,
        notes,
    })
}

async fn try_ollama_native(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<ProbeResult> {
    let url = format!("{}/api/tags", base);
    let json = fetch_json(client, &url, api_key).await?;
    let models = parse_ollama_tags(&json);
    if models.is_empty() {
        return None;
    }
    let notes = format!(
        "Ollama native ({} model{})",
        models.len(),
        if models.len() == 1 { "" } else { "s" }
    );
    Some(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::Ollama,
        engine: None,
        models,
        default_context_size: None,
        notes,
    })
}

/// The 401 or 403 `/v1/models` answers with, when it does.
async fn models_refusal(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<u16> {
    let url = format!("{}/v1/models", base);
    let resp = attach_auth(client.get(&url), api_key).send().await.ok()?;
    let status = resp.status().as_u16();
    matches!(status, 401 | 403).then_some(status)
}

/// What Probe connection says when the server turned the request away.
fn refusal_message(base: &str, status: u16, api_key: Option<&str>) -> String {
    if api_key.is_some_and(|k| !k.trim().is_empty()) {
        let fix = "Check it in Settings → API keys.";
        return format!("{base} refused the API key ({status}). {fix}");
    }
    format!("{base} needs an API key ({status}). Pick one under API Key.")
}

/// A server that answers `/v1/chat/completions` and lists no models. An
/// empty request can't start a generation;
/// a server that has the endpoint refuses it with an OpenAI error object,
/// and anything else (a 404, a proxy's HTML, a bare 400) is not one.
async fn try_chat_completions_only(
    client: &reqwest::Client,
    base: &str,
    api_key: Option<&str>,
) -> Option<ProbeResult> {
    let url = format!("{}/v1/chat/completions", base);
    let resp = attach_auth(client.post(&url).json(&serde_json::json!({})), api_key)
        .send()
        .await
        .ok()?;
    if !matches!(resp.status().as_u16(), 400 | 422) {
        return None;
    }
    let body = resp.json::<serde_json::Value>().await.ok()?;
    body.get("error").filter(|e| !e.is_null())?;
    Some(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::OpenAiCompat,
        engine: None,
        models: Vec::new(),
        default_context_size: None,
        notes: "chat completions only, no model list".to_string(),
    })
}

// ---------------------------------------------------------------------
// Amazon Bedrock
// ---------------------------------------------------------------------

const ANTHROPIC_NEEDS_KEY: &str =
    "The Anthropic API needs an API key from the Claude Console. Pick one under API Key.";

const ANTHROPIC_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// What a Claude model does with no effort sent. The Models API lists the
/// levels but not the default; these default to `medium`, the rest to `high`.
fn anthropic_default_effort(id: &str) -> &'static str {
    const MEDIUM: [&str; 4] = [
        "claude-opus-5-6",
        "claude-opus-5-5",
        "claude-sonnet-5-6",
        "claude-haiku-5-5",
    ];
    if MEDIUM.iter().any(|m| id.starts_with(m)) {
        "medium"
    } else {
        "high"
    }
}

/// List the Anthropic API's models (`GET /v1/models`, every page) with what
/// each card says: context window, vision, and effort levels.
async fn try_anthropic(
    client: &reqwest::Client,
    base: &str,
    key: &str,
) -> Result<ProbeResult, String> {
    let mut models = Vec::new();
    let mut after: Option<String> = None;
    // Far more pages than there are models; a bound all the same.
    for _ in 0..20 {
        let mut req = client
            .get(format!("{base}/v1/models"))
            .header("x-api-key", key)
            .header(
                "anthropic-version",
                haruspex_core::inference::anthropic::ANTHROPIC_VERSION,
            )
            .query(&[("limit", "1000")]);
        if let Some(id) = &after {
            req = req.query(&[("after_id", id)]);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("Couldn't reach the Anthropic API: {e}"))?;
        let status = resp.status();
        let page = resp.json::<serde_json::Value>().await.unwrap_or_default();
        if !status.is_success() {
            let said = page["error"]["message"].as_str().unwrap_or_default();
            let said: String = said.chars().take(200).collect();
            let code = status.as_u16();
            return Err(if matches!(code, 401 | 403) {
                format!(
                    "The Anthropic API refused the API key ({code}). {said} Check it in Settings → API keys."
                )
            } else {
                format!("The Anthropic API answered {code} when asked for its models. {said}")
            });
        }
        for m in page["data"].as_array().into_iter().flatten() {
            if let Some(model) = anthropic_model(m) {
                models.push(model);
            }
        }
        after = page["last_id"].as_str().map(str::to_string);
        if page["has_more"] != true || after.is_none() {
            break;
        }
    }
    let notes = match models.len() {
        1 => "1 model".to_string(),
        n => format!("{n} models"),
    };
    Ok(ProbeResult {
        base_url: base.to_string(),
        kind: BackendKind::Anthropic,
        engine: None,
        default_context_size: None,
        models,
        notes,
    })
}

/// One model from the Models API.
fn anthropic_model(m: &serde_json::Value) -> Option<NormalizedModel> {
    let id = m["id"].as_str()?;
    let caps = &m["capabilities"];
    let supported = |v: &serde_json::Value| v["supported"] == true;
    let levels: Vec<String> = ANTHROPIC_EFFORTS
        .iter()
        .filter(|l| supported(&caps["effort"][**l]))
        .map(|l| l.to_string())
        .collect();
    let reasoning = (!levels.is_empty()).then(|| ReasoningCaps {
        supported: true,
        default_enabled: true,
        toggle: "effort".into(),
        kwarg: None,
        default_effort: Some(anthropic_default_effort(id).to_string()),
        effort_levels: Some(levels),
    });
    Some(NormalizedModel {
        id: id.to_string(),
        display_name: m["display_name"].as_str().unwrap_or(id).to_string(),
        context_size: m["max_input_tokens"]
            .as_u64()
            .map(|n| n.min(u32::MAX as u64) as u32),
        vision_supported: caps.get("image_input").map(supported),
        loaded: None,
        parallel: None,
        reasoning,
        sampling: None,
    })
}

const BEDROCK_NEEDS_KEY: &str = "Amazon Bedrock needs an API key. Pick one under API Key.";

/// Where a Bedrock probe goes: the OpenAI-compatible base the chat requests
/// use, and the root of Bedrock's own API in the same Region, which has the
/// model list the first lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BedrockEndpoint {
    /// `https://bedrock-runtime.<region>.amazonaws.com/openai`
    base: String,
    /// `https://bedrock.<region>.amazonaws.com`
    control: String,
}

/// The Bedrock endpoints behind a normalized base URL, when its host is
/// `bedrock-runtime.<region>.amazonaws.com` (or the FIPS spelling). Whatever
/// path was typed, the base is the host's `/openai`.
fn bedrock_endpoint(normalized: &str) -> Option<BedrockEndpoint> {
    let url = url::Url::parse(normalized).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    if url.scheme() != "https" || !host.ends_with(".amazonaws.com") {
        return None;
    }
    let rest = host
        .strip_prefix("bedrock-runtime-fips.")
        .map(|r| format!("bedrock-fips.{r}"))
        .or_else(|| {
            host.strip_prefix("bedrock-runtime.")
                .map(|r| format!("bedrock.{r}"))
        })?;
    Some(BedrockEndpoint {
        base: format!("https://{host}/openai"),
        control: format!("https://{rest}"),
    })
}

/// Probe Amazon Bedrock. The models are the ones Bedrock's
/// `ListFoundationModels` marks as serving OpenAI chat completions, each
/// under the ID the chat endpoint takes: its own for an on-demand model, and
/// an inference profile's (`us.…`, `global.…`) for one that only runs through
/// a profile. A list the key may not read still leaves a working server,
/// with the model ID typed.
async fn try_bedrock(
    client: &reqwest::Client,
    endpoint: &BedrockEndpoint,
    key: &str,
) -> Result<ProbeResult, String> {
    let url = format!("{}/foundation-models", endpoint.control);
    let resp = attach_auth(client.get(&url), Some(key))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Amazon Bedrock: {e}"))?;
    let status = resp.status();
    let body = resp.json::<serde_json::Value>().await.ok();
    let listed = if status.is_success() {
        body
    } else {
        // A key Bedrock turns away and a key whose policy leaves out
        // `bedrock:ListFoundationModels` are both a 403; only the second can
        // still chat.
        let said = body.as_ref().and_then(|b| b["Message"].as_str());
        let said = said.or_else(|| body.as_ref().and_then(|b| b["message"].as_str()));
        let said = said.unwrap_or_default();
        let code = status.as_u16();
        if !matches!(code, 401 | 403) {
            // Throttled or failing: nothing to do with the key.
            return Err(format!(
                "Amazon Bedrock answered {code} when asked for its models. Try again."
            ));
        }
        if !said.contains("not authorized to perform") {
            let said: String = said.chars().take(200).collect();
            return Err(format!(
                "Amazon Bedrock refused the API key ({code}). {said} Check it in Settings → API keys."
            ));
        }
        None
    };
    let models = match &listed {
        Some(foundation) => {
            let profiles = bedrock_profiles(client, endpoint, key).await;
            bedrock_models(foundation, &profiles)
        }
        None => Vec::new(),
    };
    let notes = match (&listed, models.len()) {
        (None, _) => "this key can't list models".to_string(),
        (Some(_), 1) => "1 model".to_string(),
        (Some(_), n) => format!("{n} models"),
    };
    Ok(ProbeResult {
        base_url: endpoint.base.clone(),
        kind: BackendKind::Bedrock,
        engine: None,
        models,
        default_context_size: None,
        notes,
    })
}

/// Every inference profile `ListInferenceProfiles` returns, following its
/// pages. A failure is no profiles: the on-demand models still list.
async fn bedrock_profiles(
    client: &reqwest::Client,
    endpoint: &BedrockEndpoint,
    key: &str,
) -> Vec<serde_json::Value> {
    let mut profiles = Vec::new();
    let mut next: Option<String> = None;
    // Far more pages than Bedrock has profiles for; a bound all the same.
    for _ in 0..20 {
        let mut req = client
            .get(format!("{}/inference-profiles", endpoint.control))
            .query(&[("maxResults", "1000")]);
        if let Some(token) = &next {
            req = req.query(&[("nextToken", token)]);
        }
        let Ok(resp) = attach_auth(req, Some(key)).send().await else {
            break;
        };
        if !resp.status().is_success() {
            break;
        }
        let Ok(page) = resp.json::<serde_json::Value>().await else {
            break;
        };
        if let Some(list) = page["inferenceProfileSummaries"].as_array() {
            profiles.extend(list.iter().cloned());
        }
        next = page["nextToken"].as_str().map(str::to_string);
        if next.is_none() {
            break;
        }
    }
    profiles
}

/// The models a Bedrock chat request can name, sorted by ID. See
/// [`try_bedrock`] for which ID a model goes under.
fn bedrock_models(
    foundation: &serde_json::Value,
    profiles: &[serde_json::Value],
) -> Vec<NormalizedModel> {
    let summaries = foundation["modelSummaries"].as_array();
    let mut models: Vec<NormalizedModel> = Vec::new();
    for m in summaries.into_iter().flatten() {
        let Some(model_id) = m["modelId"].as_str() else {
            continue;
        };
        if m["inferenceAPIsSupported"]["openAiChatCompletions"] != true {
            continue;
        }
        let has = |list: &serde_json::Value, want: &str| {
            list.as_array().is_some_and(|a| a.iter().any(|v| v == want))
        };
        let vision = has(&m["inputModalities"], "IMAGE");
        let mut ids: Vec<&str> = Vec::new();
        if has(&m["inferenceTypesSupported"], "ON_DEMAND") {
            ids.push(model_id);
        }
        let arn_tail = format!("/{model_id}");
        for p in profiles {
            let routes_here = p["models"].as_array().is_some_and(|a| {
                a.iter()
                    .filter_map(|x| x["modelArn"].as_str())
                    .any(|arn| arn.ends_with(&arn_tail))
            });
            let active = p["status"].as_str().is_none_or(|s| s == "ACTIVE");
            if let (true, true, Some(id)) = (routes_here, active, p["inferenceProfileId"].as_str())
            {
                ids.push(id);
            }
        }
        for id in ids {
            models.push(NormalizedModel {
                id: id.to_string(),
                display_name: id.to_string(),
                context_size: None,
                vision_supported: Some(vision),
                loaded: None,
                parallel: None,
                reasoning: None,
                sampling: None,
            });
        }
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    models
}

// ---------------------------------------------------------------------
// JSON parsing helpers
// ---------------------------------------------------------------------

/// An entry from llama-toolchest's model-list endpoint, before it gets
/// turned into a `NormalizedModel`. Carries the inline `capabilities`
/// block already parsed.
#[derive(Clone, Debug)]
struct ToolchestModelEntry {
    id: String,
    name: String,
    loaded: bool,
    caps: CapabilitiesParsed,
}

/// The parsed `capabilities` object toolchest attaches to each
/// loaded-models entry. Everything is optional so a partial / older
/// server response degrades gracefully.
#[derive(Clone, Debug, Default)]
struct CapabilitiesParsed {
    context_size: Option<u32>,
    vision: Option<bool>,
    parallel: Option<u32>,
    reasoning: Option<ReasoningCaps>,
    sampling: Option<SamplingCaps>,
}

/// Parse a toolchest model list response. Handles both `{"models": [...]}`
/// and a bare `[...]` shape since we don't have the exact schema nailed
/// down — be tolerant. Fields probed: `id`, `public_name`, `name`,
/// `loaded`, `status`.
fn parse_toolchest_model_list(v: &serde_json::Value) -> Vec<ToolchestModelEntry> {
    let arr = v
        .get("models")
        .and_then(|x| x.as_array())
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| {
            let id = item
                .get("id")
                .and_then(|x| x.as_str())
                .or_else(|| item.get("model_id").and_then(|x| x.as_str()))
                .or_else(|| item.get("name").and_then(|x| x.as_str()))?
                .to_string();
            // `public_name` is toolchest's short OpenAI-style ID (e.g.
            // "unsloth-Qwen3.6-35B-A3B.UD_Q8_K_XL") and is what /v1/models
            // advertises — much friendlier in a model picker than the long
            // registry ID. Fall back through name/display_name/id for other
            // backends.
            let name = item
                .get("public_name")
                .and_then(|x| x.as_str())
                .or_else(|| item.get("name").and_then(|x| x.as_str()))
                .or_else(|| item.get("display_name").and_then(|x| x.as_str()))
                .map(|s| s.to_string())
                .unwrap_or_else(|| id.clone());
            // Accept several shapes for loaded state: a bool `loaded` field,
            // a string `status` of "loaded"/"ready", or presence in a
            // loaded-models list (handled at the call site).
            let loaded = item
                .get("loaded")
                .and_then(|x| x.as_bool())
                .or_else(|| {
                    item.get("status")
                        .and_then(|x| x.as_str())
                        .map(|s| matches!(s, "loaded" | "ready" | "running"))
                })
                .unwrap_or(true); // default to true when coming from the loaded-models endpoint
            let caps = parse_capabilities(item.get("capabilities"));
            Some(ToolchestModelEntry {
                id,
                name,
                loaded,
                caps,
            })
        })
        .collect()
}

/// Parse the inline `capabilities` object from a toolchest loaded-models
/// entry. Missing object or fields degrade to `None` so the client falls
/// back to its built-in defaults (or manual entry) per field.
fn parse_capabilities(v: Option<&serde_json::Value>) -> CapabilitiesParsed {
    let Some(v) = v else {
        return CapabilitiesParsed::default();
    };
    let as_u32 = |key: &str| v.get(key).and_then(|x| x.as_u64()).map(|n| n as u32);

    // `context_per_request` already accounts for parallel-slot KV division;
    // it's the value the client must compact against. Fall back to the raw
    // `context_size` only if the server didn't compute the per-request share.
    let context_size = as_u32("context_per_request").or_else(|| as_u32("context_size"));

    let reasoning = v.get("reasoning").and_then(|r| {
        let toggle = r.get("toggle").and_then(|x| x.as_str())?.to_string();
        // Both spellings accepted: the schema isn't nailed down, and the
        // client's fallback for a missing list is "offer no effort control at
        // all", so being strict here costs the user a working selector.
        let effort_levels = r
            .get("effort_levels")
            .or_else(|| r.get("levels"))
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .collect::<Vec<String>>()
            })
            .filter(|levels| !levels.is_empty());
        Some(ReasoningCaps {
            supported: r
                .get("supported")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            default_enabled: r
                .get("default_enabled")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
            toggle,
            // llama-toolchest sends "" when the toggle is not
            // chat_template_kwargs: no kwarg, not a kwarg named "".
            kwarg: r
                .get("kwarg")
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string()),
            effort_levels,
            default_effort: r
                .get("default_effort")
                .or_else(|| r.get("effort_default"))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        })
    });

    let sampling = v.get("sampling").map(|s| SamplingCaps {
        default: s
            .get("default")
            .map(parse_sampling_params)
            .unwrap_or_default(),
        presets: s
            .get("presets")
            .and_then(|p| p.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let name = item.get("name").and_then(|x| x.as_str())?.to_string();
                        Some(SamplingPreset {
                            name,
                            label: item
                                .get("label")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string()),
                            params: parse_sampling_params(item),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        source: s
            .get("source")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
    });

    CapabilitiesParsed {
        context_size,
        vision: v.get("vision").and_then(|x| x.as_bool()),
        parallel: as_u32("parallel"),
        reasoning,
        sampling,
    }
}

/// Pull the four sampling fields the client forwards (temperature, top_p,
/// top_k, presence_penalty) out of a JSON object. min_p / repeat_penalty
/// are intentionally ignored — the OpenAI-compat request path doesn't send
/// them.
fn parse_sampling_params(v: &serde_json::Value) -> SamplingParams {
    SamplingParams {
        temperature: v.get("temperature").and_then(|x| x.as_f64()),
        top_p: v.get("top_p").and_then(|x| x.as_f64()),
        top_k: v.get("top_k").and_then(|x| x.as_i64()),
        presence_penalty: v.get("presence_penalty").and_then(|x| x.as_f64()),
    }
}

/// One entry of an OpenAI-style `/v1/models` list.
#[derive(Clone, Debug, PartialEq)]
struct OpenAiModel {
    id: String,
    context_size: Option<u32>,
}

/// The context window an OpenAI-style model entry reports, if any. The
/// OpenAI schema has no such field, so each server names its own: vLLM
/// `max_model_len`, OpenRouter and Together `context_length`, others
/// `context_window` or `max_context_length`.
fn openai_model_context(item: &serde_json::Value) -> Option<u32> {
    [
        "max_model_len",
        "context_length",
        "context_window",
        "max_context_length",
    ]
    .iter()
    .find_map(|key| item.get(*key).and_then(|x| x.as_u64()))
    .filter(|n| *n > 0)
    .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// The context size for the server as a whole: the one every model reports,
/// or `None` when any model is silent or two disagree.
fn shared_context_size(models: &[OpenAiModel]) -> Option<u32> {
    let first = models.first()?.context_size?;
    models
        .iter()
        .all(|m| m.context_size == Some(first))
        .then_some(first)
}

/// Parse a standard OpenAI `/v1/models` response. Expected shape:
/// `{"data": [{"id": "..."}, ...]}`. Some servers return `{"models": [...]}`
/// or a bare array; handle those too.
fn parse_openai_model_list(v: &serde_json::Value) -> Vec<OpenAiModel> {
    let arr = v
        .get("data")
        .and_then(|x| x.as_array())
        .or_else(|| v.get("models").and_then(|x| x.as_array()))
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| {
            let id = item
                .get("id")
                .and_then(|x| x.as_str())
                .or_else(|| item.get("name").and_then(|x| x.as_str()))?
                .to_string();
            Some(OpenAiModel {
                id,
                context_size: openai_model_context(&item),
            })
        })
        .collect()
}

/// Parse Ollama's `/api/tags` response. Shape:
/// `{"models": [{"name": "qwen2.5:7b", "modified_at": "...", ...}, ...]}`.
fn parse_ollama_tags(v: &serde_json::Value) -> Vec<NormalizedModel> {
    let arr = v
        .get("models")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| {
            let name = item.get("name").and_then(|x| x.as_str())?.to_string();
            Some(NormalizedModel {
                display_name: name.clone(),
                id: name,
                context_size: None,
                vision_supported: None,
                loaded: None,
                parallel: None,
                reasoning: None,
                sampling: None,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_base_url_strips_trailing_slash() {
        assert_eq!(
            normalize_base_url("http://host:8080/").unwrap(),
            "http://host:8080"
        );
        assert_eq!(
            normalize_base_url("http://host:8080").unwrap(),
            "http://host:8080"
        );
    }

    #[test]
    fn normalize_base_url_strips_trailing_v1() {
        assert_eq!(
            normalize_base_url("https://api.example.com/v1").unwrap(),
            "https://api.example.com"
        );
        assert_eq!(
            normalize_base_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com"
        );
    }

    #[test]
    fn normalize_base_url_keeps_custom_paths() {
        // A non-/v1 path is preserved — some reverse-proxied setups put
        // the server behind an arbitrary prefix.
        assert_eq!(
            normalize_base_url("https://gateway.example.com/llm-api/").unwrap(),
            "https://gateway.example.com/llm-api"
        );
    }

    #[test]
    fn normalize_base_url_rejects_bad_input() {
        assert!(normalize_base_url("").is_err());
        assert!(normalize_base_url("  ").is_err());
        assert!(normalize_base_url("not a url").is_err());
        assert!(normalize_base_url("ftp://host/path").is_err());
        assert!(normalize_base_url("javascript:alert(1)").is_err());
    }

    #[test]
    fn parse_openai_model_list_standard_shape() {
        let json = serde_json::json!({
            "object": "list",
            "data": [
                { "id": "gpt-4", "object": "model" },
                { "id": "gpt-3.5-turbo", "object": "model" }
            ]
        });
        let ids: Vec<String> = parse_openai_model_list(&json)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["gpt-4", "gpt-3.5-turbo"]);
    }

    #[test]
    fn parse_openai_model_list_llama_server_shape() {
        // llama-server returns the same shape; this is just a sanity check
        // with a realistic model id format.
        let json = serde_json::json!({
            "data": [
                { "id": "Qwen3.5-9B-Q4_K_M.gguf", "object": "model" }
            ]
        });
        let ids: Vec<String> = parse_openai_model_list(&json)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["Qwen3.5-9B-Q4_K_M.gguf"]);
    }

    #[test]
    fn parse_openai_model_list_reads_vllm_max_model_len() {
        let json = serde_json::json!({
            "object": "list",
            "data": [{ "id": "Qwen/Qwen3-32B", "object": "model", "max_model_len": 40960 }]
        });
        let models = parse_openai_model_list(&json);
        assert_eq!(models[0].context_size, Some(40960));
        assert_eq!(shared_context_size(&models), Some(40960));
    }

    #[test]
    fn parse_openai_model_list_reads_context_length() {
        let json = serde_json::json!({
            "data": [
                { "id": "a", "context_length": 131072 },
                { "id": "b", "context_window": 32768 },
                { "id": "c", "max_context_length": 8192 }
            ]
        });
        let sizes: Vec<Option<u32>> = parse_openai_model_list(&json)
            .into_iter()
            .map(|m| m.context_size)
            .collect();
        assert_eq!(sizes, vec![Some(131072), Some(32768), Some(8192)]);
    }

    #[test]
    fn parse_openai_model_list_leaves_context_empty_when_unreported() {
        // MiniMax's list: id, object, created, owned_by and nothing else.
        let json = serde_json::json!({
            "data": [
                { "id": "MiniMax-M3", "object": "model", "created": 1, "owned_by": "minimax" },
                { "id": "bad", "context_length": 0 }
            ]
        });
        let models = parse_openai_model_list(&json);
        assert_eq!(models[0].context_size, None);
        assert_eq!(models[1].context_size, None);
        assert_eq!(shared_context_size(&models), None);
    }

    #[test]
    fn shared_context_size_needs_every_model_to_agree() {
        let m = |id: &str, ctx: Option<u32>| OpenAiModel {
            id: id.into(),
            context_size: ctx,
        };
        assert_eq!(
            shared_context_size(&[m("a", Some(8192)), m("b", Some(8192))]),
            Some(8192)
        );
        assert_eq!(
            shared_context_size(&[m("a", Some(8192)), m("b", Some(4096))]),
            None
        );
        assert_eq!(
            shared_context_size(&[m("a", Some(8192)), m("b", None)]),
            None
        );
        assert_eq!(shared_context_size(&[]), None);
    }

    #[test]
    fn parse_openai_model_list_tolerates_missing_data_wrapper() {
        let json = serde_json::json!([
            { "id": "model-a" },
            { "id": "model-b" }
        ]);
        let ids: Vec<String> = parse_openai_model_list(&json)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, vec!["model-a", "model-b"]);
    }

    #[test]
    fn parse_ollama_tags_returns_model_names() {
        let json = serde_json::json!({
            "models": [
                { "name": "qwen2.5:7b", "modified_at": "2024-01-01", "size": 4700000000_u64 },
                { "name": "llama3.1:8b", "modified_at": "2024-02-01", "size": 5100000000_u64 }
            ]
        });
        let models = parse_ollama_tags(&json);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "qwen2.5:7b");
        assert_eq!(models[1].id, "llama3.1:8b");
    }

    #[test]
    fn parse_toolchest_model_list_standard() {
        let json = serde_json::json!({
            "models": [
                { "id": "qwen-7b", "name": "Qwen 7B", "loaded": true },
                { "id": "llama-8b", "name": "Llama 8B", "loaded": false }
            ]
        });
        let models = parse_toolchest_model_list(&json);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "qwen-7b");
        assert_eq!(models[0].name, "Qwen 7B");
        assert!(models[0].loaded);
        assert!(!models[1].loaded);
    }

    #[test]
    fn parse_toolchest_model_list_prefers_public_name() {
        // The post-API-consistency-fix shape from /api/service/loaded-models:
        // entries carry a `public_name` field with the OpenAI-style short ID.
        // Display should prefer it over the long registry-style `id` so the
        // model picker is readable.
        let json = serde_json::json!({
            "models": [
                {
                    "id": "unsloth--Qwen3.6-35B-A3B-GGUF--Qwen3.6-35B-A3B-UD-Q8_K_XL",
                    "public_name": "unsloth-Qwen3.6-35B-A3B.UD_Q8_K_XL",
                    "registry_id": "unsloth--Qwen3.6-35B-A3B-GGUF--Qwen3.6-35B-A3B-UD-Q8_K_XL",
                    "status": "unloaded"
                }
            ]
        });
        let models = parse_toolchest_model_list(&json);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "unsloth-Qwen3.6-35B-A3B.UD_Q8_K_XL");
        assert!(!models[0].loaded);
    }

    #[test]
    fn parse_toolchest_model_list_status_string() {
        // Loaded state expressed as a string instead of a bool.
        let json = serde_json::json!({
            "models": [
                { "id": "a", "status": "loaded" },
                { "id": "b", "status": "unloaded" }
            ]
        });
        let models = parse_toolchest_model_list(&json);
        assert!(models[0].loaded);
        assert!(!models[1].loaded);
    }

    #[test]
    fn parse_capabilities_empty_kwarg_is_none() {
        // llama-toolchest sends "" when the toggle is not chat_template_kwargs.
        let json = serde_json::json!({
            "reasoning": {
                "supported": true,
                "default_enabled": true,
                "toggle": "reasoning_effort",
                "kwarg": "",
                "effort_levels": ["low", "high"]
            }
        });
        let r = parse_capabilities(Some(&json))
            .reasoning
            .expect("reasoning present");
        assert_eq!(r.kwarg, None);
        assert_eq!(r.toggle, "reasoning_effort");
    }

    #[test]
    fn parse_capabilities_full_object() {
        let json = serde_json::json!({
            "context_length": 262144,
            "context_size": 131072,
            "context_per_request": 32768,
            "parallel": 4,
            "vision": true,
            "tools": true,
            "reasoning": {
                "supported": true,
                "default_enabled": true,
                "toggle": "chat_template_kwargs",
                "kwarg": "enable_thinking"
            },
            "sampling": {
                "source": "readme",
                "default": { "temperature": 1.0, "top_p": 0.95, "top_k": 20, "presence_penalty": 1.5 },
                "presets": [
                    { "name": "thinking", "label": "Thinking mode", "temperature": 0.6, "top_p": 0.95, "top_k": 20 },
                    { "name": "non-thinking", "temperature": 0.7, "top_p": 0.8 }
                ]
            }
        });
        let caps = parse_capabilities(Some(&json));
        // context_per_request wins over the raw context_size.
        assert_eq!(caps.context_size, Some(32768));
        assert_eq!(caps.vision, Some(true));
        assert_eq!(caps.parallel, Some(4));

        let r = caps.reasoning.expect("reasoning present");
        assert!(r.supported);
        assert!(r.default_enabled);
        assert_eq!(r.toggle, "chat_template_kwargs");
        assert_eq!(r.kwarg.as_deref(), Some("enable_thinking"));

        let s = caps.sampling.expect("sampling present");
        assert_eq!(s.source.as_deref(), Some("readme"));
        assert_eq!(s.default.temperature, Some(1.0));
        assert_eq!(s.presets.len(), 2);
        assert_eq!(s.presets[0].name, "thinking");
        assert_eq!(s.presets[0].label.as_deref(), Some("Thinking mode"));
        assert_eq!(s.presets[0].params.temperature, Some(0.6));
        // A preset that omits a field leaves it None for the client to fill.
        assert_eq!(s.presets[1].params.top_k, None);
    }

    #[test]
    fn parse_capabilities_reads_effort_levels_in_both_spellings() {
        for key in ["effort_levels", "levels"] {
            let json = serde_json::json!({
                "reasoning": {
                    "supported": true,
                    "toggle": "reasoning_effort",
                    key: ["low", "medium", "xhigh"],
                    "default_effort": "xhigh"
                }
            });
            let r = parse_capabilities(Some(&json))
                .reasoning
                .expect("reasoning present");
            assert_eq!(
                r.effort_levels.as_deref(),
                Some(["low".to_string(), "medium".to_string(), "xhigh".to_string()].as_slice()),
                "levels not read from key {}",
                key
            );
            assert_eq!(r.default_effort.as_deref(), Some("xhigh"));
        }
    }

    /// A mechanism named without a vocabulary must stay `None` rather than
    /// become an empty list — the client treats "no levels" as "offer no
    /// effort control", and an empty Vec would read as an enumerated nothing.
    #[test]
    fn parse_capabilities_effort_levels_absent_or_unusable_stay_none() {
        let cases = [
            serde_json::json!({ "reasoning": { "supported": true, "toggle": "reasoning_effort" } }),
            serde_json::json!({
                "reasoning": { "supported": true, "toggle": "reasoning_effort", "effort_levels": [] }
            }),
            serde_json::json!({
                "reasoning": { "supported": true, "toggle": "reasoning_effort", "effort_levels": [1, 2] }
            }),
        ];
        for json in cases {
            let r = parse_capabilities(Some(&json))
                .reasoning
                .expect("reasoning present");
            assert!(r.effort_levels.is_none(), "unexpected levels for {}", json);
            assert!(r.default_effort.is_none());
        }
    }

    #[test]
    fn parse_capabilities_falls_back_to_context_size() {
        // No per-request value: use the raw context_size.
        let json = serde_json::json!({ "context_size": 65536, "vision": false });
        let caps = parse_capabilities(Some(&json));
        assert_eq!(caps.context_size, Some(65536));
        assert_eq!(caps.vision, Some(false));
    }

    #[test]
    fn parse_capabilities_missing_object() {
        let caps = parse_capabilities(None);
        assert_eq!(caps.context_size, None);
        assert_eq!(caps.vision, None);
        assert_eq!(caps.parallel, None);
        assert!(caps.reasoning.is_none());
        assert!(caps.sampling.is_none());
    }

    #[test]
    fn parse_toolchest_list_carries_capabilities() {
        let json = serde_json::json!({
            "models": [
                {
                    "id": "qwen-9b",
                    "public_name": "Qwen 9B",
                    "status": "loaded",
                    "capabilities": { "context_per_request": 8192, "vision": true, "parallel": 2 }
                }
            ]
        });
        let models = parse_toolchest_model_list(&json);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].caps.context_size, Some(8192));
        assert_eq!(models[0].caps.vision, Some(true));
        assert_eq!(models[0].caps.parallel, Some(2));
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    /// Replies recorded from the pinned llama-server running Qwen 3.5 4B,
    /// with and without its projector.
    #[tokio::test]
    async fn a_llama_server_reads_images_only_with_a_projector() {
        use axum::routing::get;
        use axum::Router;
        for (props, models, vision) in [
            (
                include_str!("fixtures/llama_server_props_text.json"),
                include_str!("fixtures/llama_server_models_text.json"),
                false,
            ),
            (
                include_str!("fixtures/llama_server_props_mmproj.json"),
                include_str!("fixtures/llama_server_models_mmproj.json"),
                true,
            ),
        ] {
            let json = |body: &'static str| {
                get(move || async move { ([("content-type", "application/json")], body) })
            };
            let app = Router::new()
                .route("/props", json(props))
                .route("/v1/models", json(models));
            let result = probe_inference_server(serve(app).await, None)
                .await
                .unwrap();
            assert_eq!(result.kind, BackendKind::LlamaServer);
            assert_eq!(result.models.len(), 1);
            assert_eq!(result.models[0].vision_supported, Some(vision));
        }
    }

    /// Two pages of the Models API, as `GET /v1/models` sends them.
    #[tokio::test]
    async fn anthropic_models_list_with_context_vision_and_effort() {
        use axum::extract::Query;
        use axum::http::{HeaderMap, StatusCode};
        use axum::routing::get;
        use axum::{Json, Router};
        use std::collections::HashMap;
        let models = get(
            |headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                if headers.get("x-api-key").map(|v| v.as_bytes()) != Some(b"sk-ant-good") {
                    let body = serde_json::json!({ "type": "error",
                    "error": { "type": "authentication_error", "message": "invalid x-api-key" } });
                    return (StatusCode::UNAUTHORIZED, Json(body));
                }
                let effort = serde_json::json!({ "supported": true,
                "low": { "supported": true }, "medium": { "supported": true },
                "high": { "supported": true }, "xhigh": { "supported": true },
                "max": { "supported": true } });
                let page = if !q.contains_key("after_id") {
                    serde_json::json!({ "has_more": true, "last_id": "claude-opus-5-5", "data": [{
                        "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5",
                        "max_input_tokens": 1_000_000, "max_tokens": 128_000,
                        "capabilities": { "image_input": { "supported": true }, "effort": effort }
                    }]})
                } else {
                    serde_json::json!({ "has_more": false, "last_id": "claude-haiku-4-5", "data": [{
                        "id": "claude-haiku-4-5", "display_name": "Claude Haiku 4.5",
                        "max_input_tokens": 200_000, "max_tokens": 64_000,
                        "capabilities": { "image_input": { "supported": true },
                            "effort": { "supported": false, "low": { "supported": false } } }
                    }]})
                };
                (StatusCode::OK, Json(page))
            },
        );
        let base = serve(Router::new().route("/v1/models", models)).await;
        let client = crate::sidecar_util::http_client(PROBE_TIMEOUT);

        let result = try_anthropic(&client, &base, "sk-ant-good").await.unwrap();
        assert_eq!(result.kind, BackendKind::Anthropic);
        assert_eq!(result.notes, "2 models");
        let opus = &result.models[0];
        assert_eq!(opus.id, "claude-opus-5-5");
        assert_eq!(opus.display_name, "Claude Opus 5.5");
        assert_eq!(opus.context_size, Some(1_000_000));
        assert_eq!(opus.vision_supported, Some(true));
        let reasoning = opus.reasoning.as_ref().unwrap();
        assert_eq!(
            reasoning.effort_levels.as_deref(),
            Some(&["low", "medium", "high", "xhigh", "max"].map(String::from)[..])
        );
        assert_eq!(reasoning.default_effort.as_deref(), Some("medium"));
        let haiku = &result.models[1];
        assert_eq!(haiku.context_size, Some(200_000));
        assert!(haiku.reasoning.is_none());

        let refused = try_anthropic(&client, &base, "sk-ant-bad")
            .await
            .unwrap_err();
        assert!(refused.contains("refused the API key (401)"), "{refused}");
        assert!(refused.contains("invalid x-api-key"), "{refused}");
    }

    #[test]
    fn anthropic_default_effort_is_medium_where_the_api_says_so() {
        for id in ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5"] {
            assert_eq!(anthropic_default_effort(id), "medium", "{id}");
        }
        for id in ["claude-opus-5", "claude-sonnet-5-5", "claude-fable-5-2"] {
            assert_eq!(anthropic_default_effort(id), "high", "{id}");
        }
    }

    #[tokio::test]
    async fn anthropic_needs_a_key_before_any_request() {
        let err = probe_inference_server("https://api.anthropic.com/v1".into(), None)
            .await
            .unwrap_err();
        assert_eq!(err, ANTHROPIC_NEEDS_KEY);
    }

    #[test]
    fn props_without_modalities_leave_vision_unknown() {
        let props = serde_json::json!({ "default_generation_settings": { "n_ctx": 4096 } });
        assert_eq!(props_vision(&props), None);
    }

    const OPENAI_ERROR: &str = r#"{"error":{"message":"missing parameters"}}"#;

    /// A gateway with chat completions and nothing else.
    #[tokio::test]
    async fn a_server_with_chat_completions_and_no_model_list_is_detected() {
        use axum::http::StatusCode;
        use axum::routing::post;
        use axum::Router;
        let refuse = post(|| async { (StatusCode::BAD_REQUEST, OPENAI_ERROR) });
        let app = Router::new().route("/openai/v1/chat/completions", refuse);
        let base = format!("{}/openai", serve(app).await);
        let typed = format!("{base}/v1");
        let result = probe_inference_server(typed, None).await.unwrap();
        assert_eq!(result.kind, BackendKind::OpenAiCompat);
        assert_eq!(result.base_url, base);
        assert!(result.models.is_empty());
        assert_eq!(result.default_context_size, None);
    }

    #[tokio::test]
    async fn a_server_without_chat_completions_is_not_detected() {
        use axum::http::StatusCode;
        use axum::routing::post;
        use axum::Router;
        // A 400 that is not an OpenAI error, and a path that is not there.
        let refuse = post(|| async { (StatusCode::BAD_REQUEST, "Bad Request") });
        let app = Router::new().route("/plain/v1/chat/completions", refuse);
        let url = serve(app).await;
        for base in [format!("{url}/plain"), format!("{url}/missing")] {
            let err = probe_inference_server(base, None).await.unwrap_err();
            assert!(err.contains("Couldn't detect"), "{err}");
        }
    }

    /// Such as Amazon Bedrock's `bedrock-mantle`: a model list that wants a key.
    #[tokio::test]
    async fn a_model_list_that_refuses_the_key_says_so() {
        use axum::http::StatusCode;
        use axum::routing::{get, post};
        let list = get(|| async { StatusCode::UNAUTHORIZED });
        let chat = post(|| async { (StatusCode::BAD_REQUEST, OPENAI_ERROR) });
        let app = axum::Router::new()
            .route("/v1/models", list)
            .route("/v1/chat/completions", chat);
        let url = serve(app).await;
        let none = probe_inference_server(url.clone(), None).await.unwrap_err();
        assert!(none.contains("needs an API key (401)"), "{none}");
        let key = Some("wrong".to_string());
        let wrong = probe_inference_server(url, key).await.unwrap_err();
        assert!(wrong.contains("refused the API key (401)"), "{wrong}");
    }

    #[test]
    fn backend_kinds_are_spelled_as_the_window_reads_them() {
        let spelled = |k: BackendKind| serde_json::to_value(k).unwrap();
        assert_eq!(spelled(BackendKind::OpenAiCompat), "openai-compat");
        assert_eq!(spelled(BackendKind::LlamaToolchest), "llama-toolchest");
        assert_eq!(spelled(BackendKind::LlamaServer), "llama-server");
        assert_eq!(spelled(BackendKind::Ollama), "ollama");
        assert_eq!(spelled(BackendKind::Bedrock), "bedrock");
        assert_eq!(spelled(BackendKind::Anthropic), "anthropic");
    }

    #[test]
    fn bedrock_is_told_by_its_host_whatever_path_was_typed() {
        let host = "https://bedrock-runtime.us-west-2.amazonaws.com";
        let want = BedrockEndpoint {
            base: format!("{host}/openai"),
            control: "https://bedrock.us-west-2.amazonaws.com".to_string(),
        };
        for typed in ["", "/", "/openai", "/openai/v1", "/openai/v1/"] {
            let normalized = normalize_base_url(&format!("{host}{typed}")).unwrap();
            assert_eq!(bedrock_endpoint(&normalized), Some(want.clone()), "{typed}");
        }
        let fips = bedrock_endpoint("https://bedrock-runtime-fips.us-east-1.amazonaws.com");
        assert_eq!(
            fips.unwrap().control,
            "https://bedrock-fips.us-east-1.amazonaws.com"
        );
        for other in [
            "https://bedrock-mantle.us-west-2.api.aws",
            "https://bedrock-runtime.us-west-2.amazonaws.com.evil.example",
            "http://bedrock-runtime.us-west-2.amazonaws.com",
            "http://localhost:8080",
        ] {
            assert_eq!(bedrock_endpoint(other), None, "{other}");
        }
    }

    fn bedrock_fixture() -> (serde_json::Value, Vec<serde_json::Value>) {
        let model = |id: &str, chat: bool, types: &[&str], input: &[&str]| {
            serde_json::json!({
                "modelId": id,
                "inferenceAPIsSupported": { "openAiChatCompletions": chat },
                "inferenceTypesSupported": types,
                "inputModalities": input
            })
        };
        let foundation = serde_json::json!({ "modelSummaries": [
            model("qwen.qwen3-32b-v1:0", true, &["ON_DEMAND"], &["TEXT"]),
            model("openai.gpt-5.5", true, &["INFERENCE_PROFILE"], &["TEXT", "IMAGE"]),
            model("amazon.titan-embed-text-v2:0", false, &["ON_DEMAND"], &["TEXT"]),
            model("anthropic.claude-x", false, &["INFERENCE_PROFILE"], &["TEXT"])
        ]});
        let profile = |id: &str, model: &str, status: &str| {
            serde_json::json!({
                "inferenceProfileId": id,
                "status": status,
                "models": [
                    { "modelArn": format!("arn:aws:bedrock:::foundation-model/{model}") },
                    { "modelArn": format!("arn:aws:bedrock:us-west-2::foundation-model/{model}") }
                ]
            })
        };
        let profiles = vec![
            profile("us.openai.gpt-5.5", "openai.gpt-5.5", "ACTIVE"),
            profile("global.openai.gpt-5.5", "openai.gpt-5.5", "ACTIVE"),
            profile("eu.openai.gpt-5.5", "openai.gpt-5.5", "LEGACY"),
            profile("us.openai.gpt-5.5-pro", "openai.gpt-5.5-pro", "ACTIVE"),
            profile("us.anthropic.claude-x", "anthropic.claude-x", "ACTIVE"),
        ];
        (foundation, profiles)
    }

    #[test]
    fn bedrock_lists_each_chat_model_under_the_id_a_request_takes() {
        let (foundation, profiles) = bedrock_fixture();
        let models = bedrock_models(&foundation, &profiles);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        // An on-demand model by its own ID; a profile-only one by each active
        // profile, never by its own; nothing that can't do chat completions.
        assert_eq!(
            ids,
            [
                "global.openai.gpt-5.5",
                "qwen.qwen3-32b-v1:0",
                "us.openai.gpt-5.5"
            ]
        );
        assert_eq!(models[0].vision_supported, Some(true));
        assert_eq!(models[1].vision_supported, Some(false));
        assert_eq!(models[1].context_size, None);
    }

    fn bedrock_at(url: &str) -> BedrockEndpoint {
        BedrockEndpoint {
            base: format!("{url}/openai"),
            control: url.to_string(),
        }
    }

    #[tokio::test]
    async fn bedrock_probe_reads_both_lists_with_the_key() {
        use axum::http::HeaderMap;
        use axum::routing::get;
        use axum::{Json, Router};
        let (foundation, profiles) = bedrock_fixture();
        let keyed = |h: &HeaderMap| h.get("authorization").is_some_and(|v| v == "Bearer k");
        let models = get(move |h: HeaderMap| async move {
            assert!(keyed(&h));
            Json(foundation)
        });
        let routes = get(move |h: HeaderMap| async move {
            assert!(keyed(&h));
            Json(serde_json::json!({ "inferenceProfileSummaries": profiles }))
        });
        let app = Router::new()
            .route("/foundation-models", models)
            .route("/inference-profiles", routes);
        let url = serve(app).await;
        let client = crate::sidecar_util::http_client(PROBE_TIMEOUT);
        let result = try_bedrock(&client, &bedrock_at(&url), "k").await.unwrap();
        assert_eq!(result.kind, BackendKind::Bedrock);
        assert_eq!(result.base_url, format!("{url}/openai"));
        assert_eq!(result.models.len(), 3);
        assert_eq!(result.notes, "3 models");
    }

    #[tokio::test]
    async fn bedrock_probe_tells_a_refused_key_from_one_that_may_not_list() {
        use axum::http::StatusCode;
        use axum::routing::get;
        use axum::Router;
        let client = crate::sidecar_util::http_client(PROBE_TIMEOUT);

        let bad = r#"{"Message":"Authentication failed: Please make sure your API Key is valid."}"#;
        let refuse = get(move || async move { (StatusCode::FORBIDDEN, bad) });
        let url = serve(Router::new().route("/foundation-models", refuse)).await;
        let err = try_bedrock(&client, &bedrock_at(&url), "k")
            .await
            .unwrap_err();
        assert!(err.contains("refused the API key (403)"), "{err}");
        assert!(err.contains("Authentication failed"), "{err}");

        let busy = get(|| async { StatusCode::TOO_MANY_REQUESTS });
        let url = serve(Router::new().route("/foundation-models", busy)).await;
        let err = try_bedrock(&client, &bedrock_at(&url), "k")
            .await
            .unwrap_err();
        assert!(err.contains("answered 429"), "{err}");
        assert!(!err.contains("API key"), "{err}");

        let denied =
            r#"{"Message":"User: x is not authorized to perform: bedrock:ListFoundationModels"}"#;
        let deny = get(move || async move { (StatusCode::FORBIDDEN, denied) });
        let url = serve(Router::new().route("/foundation-models", deny)).await;
        let result = try_bedrock(&client, &bedrock_at(&url), "k").await.unwrap();
        assert_eq!(result.kind, BackendKind::Bedrock);
        assert!(result.models.is_empty());
    }

    #[tokio::test]
    async fn bedrock_without_a_key_is_refused_before_any_request() {
        let url = "https://bedrock-runtime.us-west-2.amazonaws.com/openai".to_string();
        for key in [None, Some("  ".to_string())] {
            let err = probe_inference_server(url.clone(), key).await.unwrap_err();
            assert_eq!(err, BEDROCK_NEEDS_KEY);
        }
    }

    #[test]
    fn a_toolchest_status_names_its_engine() {
        let engine = |v: serde_json::Value| status_engine(&v);
        assert_eq!(
            engine(serde_json::json!({"state": "running", "engine": "vllm"})),
            Some("vllm".into())
        );
        assert_eq!(
            engine(serde_json::json!({"engine": " llama.cpp "})),
            Some("llama.cpp".into())
        );
        assert_eq!(engine(serde_json::json!({"state": "running"})), None);
        assert_eq!(engine(serde_json::json!({"engine": ""})), None);
        assert_eq!(engine(serde_json::json!({"engine": 3})), None);
        assert_eq!(
            engine(serde_json::json!({"engine": "x".repeat(100)})).map(|e| e.len()),
            Some(32)
        );
    }
}
