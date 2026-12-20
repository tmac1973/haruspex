//! Tauri commands for Rust-side OpenAI-compatible inference and the `EventBus` window bridge.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter};

use crate::sync_util::LockExt;
use haruspex_core::events::EventBus;
use haruspex_core::inference::{
    resolve_backend_descriptor, BackendDescriptor, CancellationToken, ChatRequest, InferenceClient,
    InferenceError, InferenceTlsMode, ResolveDescriptorInput, StreamChunk, Wire,
};
use haruspex_core::secrets::SecretRedactor;

/// Managed Tauri state for in-flight inference requests and secret redaction.
#[derive(Default)]
pub struct InferenceRuntime {
    client: InferenceClient,
    active: Mutex<HashMap<String, CancellationToken>>,
}

impl InferenceRuntime {
    pub fn new() -> Self {
        let redactor = SecretRedactor::new();
        redactor.register_all(crate::secrets::known_values());
        Self {
            client: InferenceClient::new(redactor),
            active: Mutex::new(HashMap::new()),
        }
    }

    fn sync_secrets(&self) {
        self.client
            .redactor()
            .register_all(crate::secrets::known_values());
    }

    fn register_token(&self, id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        self.active
            .lock_or_recover()
            .insert(id.to_string(), token.clone());
        token
    }

    fn remove_token(&self, id: &str) {
        self.active.lock_or_recover().remove(id);
    }

    pub fn cancel(&self, id: &str) {
        if let Some(token) = self.active.lock_or_recover().remove(id) {
            token.cancel();
        }
    }
}

/// Forward every [`haruspex_core::events::SequencedEvent`] published onto `bus`
/// to Tauri windows as `"core-event"`.
pub fn spawn_event_bus_bridge(app: AppHandle, bus: EventBus) {
    let mut rx = bus.subscribe();
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let _ = app.emit("core-event", &ev);
        }
    });
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn inference_complete(
    state: tauri::State<'_, InferenceRuntime>,
    request_id: Option<String>,
    url: String,
    headers: HashMap<String, String>,
    body: Value,
    model: Option<String>,
    tls_mode: Option<InferenceTlsMode>,
    max_retries: Option<u32>,
    wire: Option<Wire>,
) -> Result<Value, InferenceError> {
    state.sync_secrets();
    let token = match request_id.as_deref() {
        Some(id) if !id.is_empty() => state.register_token(id),
        _ => CancellationToken::new(),
    };
    let req = ChatRequest {
        url,
        headers,
        body,
        model,
        tls_mode,
        max_retries,
        wire: wire.unwrap_or_default(),
    };
    let result = state.client.chat_completion(&req, token).await;
    if let Some(id) = request_id.as_deref() {
        state.remove_token(id);
    }
    result
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn inference_stream_start(
    state: tauri::State<'_, InferenceRuntime>,
    stream_id: String,
    url: String,
    headers: HashMap<String, String>,
    body: Value,
    model: Option<String>,
    tls_mode: Option<InferenceTlsMode>,
    max_retries: Option<u32>,
    wire: Option<Wire>,
    on_chunk: Channel<StreamChunk>,
) -> Result<(), InferenceError> {
    state.sync_secrets();
    let token = state.register_token(&stream_id);
    let req = ChatRequest {
        url,
        headers,
        body,
        model,
        tls_mode,
        max_retries,
        wire: wire.unwrap_or_default(),
    };
    let result = state
        .client
        .chat_completion_stream(&req, token, |chunk| {
            let _ = on_chunk.send(chunk);
        })
        .await;
    state.remove_token(&stream_id);
    result
}

#[tauri::command]
pub fn inference_stream_cancel(
    state: tauri::State<'_, InferenceRuntime>,
    stream_id: String,
) -> Result<(), String> {
    state.cancel(&stream_id);
    Ok(())
}

#[tauri::command]
pub fn inference_resolve_descriptor(
    input: ResolveDescriptorInput,
) -> Result<BackendDescriptor, String> {
    Ok(resolve_backend_descriptor(
        &input,
        Some(&crate::secrets::AppSecretStore),
    ))
}
