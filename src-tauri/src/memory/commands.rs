//! The Tauri commands of `haruspex_services::memory::commands`.

use crate::db::*;
use crate::memory::embedder;
use haruspex_core::chat::ChatTurnService;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

/// Where this install caches the ONNX weights.
fn model_cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {}", e))?;
    Ok(embedder::cache_dir(&data_dir))
}

/// Whether the embedding model is on disk. Pure file check — the Settings UI
/// calls it on render, so it must not initialize ONNX or touch the network.
#[tauri::command]
pub async fn memory_model_present(app: AppHandle) -> Result<bool, String> {
    haruspex_services::memory::commands::memory_model_present(model_cache_dir(&app)?).await
}

/// Download the embedding model. Only the consent flow calls this.
#[tauri::command]
pub async fn memory_download_model(app: AppHandle) -> Result<(), String> {
    haruspex_services::memory::commands::memory_download_model(model_cache_dir(&app)?).await
}

/// Release the loaded ONNX session. Called when memory is switched off — an
/// idle session is tens of MB resident for nothing.
#[tauri::command]
pub async fn memory_unload_model() -> Result<(), String> {
    haruspex_services::memory::commands::memory_unload_model().await
}

/// Embed and store one fact. Returns the new memory's id.
#[tauri::command]
pub async fn memory_add(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    content: String,
    category: String,
    source_conversation_id: Option<String>,
    origin: Option<String>,
) -> Result<String, String> {
    haruspex_services::memory::commands::memory_add(
        model_cache_dir(&app)?,
        &state,
        content,
        category,
        source_conversation_id,
        origin,
    )
    .await
}

/// The closest stored memory to `content`, if any is at least `threshold`
/// similar. The dedupe check extraction runs per candidate fact.
#[tauri::command]
pub async fn memory_find_similar(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    content: String,
    threshold: f32,
) -> Result<Option<MemoryHit>, String> {
    haruspex_services::memory::commands::memory_find_similar(
        model_cache_dir(&app)?,
        &state,
        content,
        threshold,
    )
    .await
}

/// Pairs of stored memories that read alike, most alike first: the
/// candidates for Settings → Memory's tidy-up.
#[tauri::command]
pub async fn memory_similar_pairs(
    state: tauri::State<'_, Database>,
    min_similarity: f32,
    limit: usize,
) -> Result<Vec<MemoryPair>, String> {
    haruspex_services::memory::commands::memory_similar_pairs(&state, min_similarity, limit).await
}

/// Merge duplicates into one: `keep_id` takes `content` (re-embedded) and
/// every id in `delete_ids` is removed.
#[tauri::command]
pub async fn memory_merge(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    keep_id: String,
    delete_ids: Vec<String>,
    content: String,
) -> Result<(), String> {
    haruspex_services::memory::commands::memory_merge(
        model_cache_dir(&app)?,
        &state,
        keep_id,
        delete_ids,
        content,
    )
    .await
}

/// The user left a chat in the window: distil its new turns now rather than
/// after core's quiet delay. Async so the pass is spawned on the runtime.
#[tauri::command]
pub async fn memory_extract_now(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<(), String> {
    haruspex_services::memory::commands::memory_extract_now(&service, None, conversation_id).await
}

/// Memory was switched off: drop every pending extraction pass, and stop the
/// one that is running.
#[tauri::command]
pub async fn memory_extract_cancel(
    service: tauri::State<'_, Arc<ChatTurnService>>,
) -> Result<(), String> {
    haruspex_services::memory::commands::memory_extract_cancel(&service).await
}

/// Record that a memory was seen again — bumps recency and use count.
#[tauri::command]
pub async fn memory_touch(state: tauri::State<'_, Database>, id: String) -> Result<(), String> {
    haruspex_services::memory::commands::memory_touch(&state, id).await
}

#[tauri::command]
pub async fn memory_list(
    state: tauri::State<'_, Database>,
    offset: i64,
    limit: i64,
    filter: Option<String>,
) -> Result<Vec<MemoryMeta>, String> {
    haruspex_services::memory::commands::memory_list(&state, offset, limit, filter).await
}

#[tauri::command]
pub async fn memory_count(state: tauri::State<'_, Database>) -> Result<i64, String> {
    haruspex_services::memory::commands::memory_count(&state).await
}

/// Edit a memory's text. Re-embeds, because the vector is the other half of
/// the same fact — leaving it stale would recall the row for the old wording
/// and then show the new one.
#[tauri::command]
pub async fn memory_update(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    id: String,
    content: String,
) -> Result<bool, String> {
    haruspex_services::memory::commands::memory_update(model_cache_dir(&app)?, &state, id, content)
        .await
}

#[tauri::command]
pub async fn memory_delete(state: tauri::State<'_, Database>, id: String) -> Result<bool, String> {
    haruspex_services::memory::commands::memory_delete(&state, id).await
}

#[tauri::command]
pub async fn memory_delete_all(state: tauri::State<'_, Database>) -> Result<i64, String> {
    haruspex_services::memory::commands::memory_delete_all(&state).await
}

#[tauri::command]
pub async fn conversation_memory_cursor(
    state: tauri::State<'_, Database>,
    conversation_id: String,
) -> Result<MemoryCursor, String> {
    haruspex_services::memory::commands::conversation_memory_cursor(&state, conversation_id).await
}

#[tauri::command]
pub async fn conversation_set_memory_enabled(
    state: tauri::State<'_, Database>,
    conversation_id: String,
    enabled: bool,
) -> Result<(), String> {
    haruspex_services::memory::commands::conversation_set_memory_enabled(
        &state,
        conversation_id,
        enabled,
    )
    .await
}
