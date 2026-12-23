//! IPC surface for agentic memory.
//!
//! Kept apart from `commands.rs` (already ~400 lines of conversation, job and
//! run wrappers) because these differ in one important way: they embed as
//! well as query. Embedding is ONNX inference — CPU-bound, hundreds of
//! milliseconds on a cold session — so every command here runs inside
//! `spawn_blocking`, never on the main thread. The arboard freeze is the
//! precedent: blocking the main thread wedges WebKitGTK.
//!
//! The frontend never sees or supplies a vector. It sends text; Rust owns
//! embed, store and search.

use crate::db::*;
use crate::memory::embedder;
use haruspex_core::chat::ChatTurnService;
use std::path::PathBuf;
use std::sync::Arc;

/// Run a database operation on the blocking thread pool.
async fn on_pool<T, F>(db: UserDb, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(UserDb) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || f(db))
        .await
        .map_err(|e| format!("db task panicked: {e}"))?
}

/// Run memory work off the main thread, with the model cache dir.
async fn on_pool_with_model<T, F>(dir: PathBuf, db: UserDb, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(UserDb, PathBuf) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || f(db, dir))
        .await
        .map_err(|e| format!("memory task panicked: {e}"))?
}

use crate::time_util::now_ms;

/// Whether the embedding model is on disk. Pure file check — the Settings UI
/// calls it on render, so it must not initialize ONNX or touch the network.
pub async fn memory_model_present(cache_dir: PathBuf) -> Result<bool, String> {
    let dir = cache_dir;
    tokio::task::spawn_blocking(move || embedder::model_present(&dir))
        .await
        .map_err(|e| format!("memory task panicked: {e}"))
}

/// Download the embedding model. Only the consent flow calls this.
pub async fn memory_download_model(cache_dir: PathBuf) -> Result<(), String> {
    let dir = cache_dir;
    tokio::task::spawn_blocking(move || embedder::ensure_model(&dir))
        .await
        .map_err(|e| format!("memory task panicked: {e}"))?
}

/// Release the loaded ONNX session. Called when memory is switched off — an
/// idle session is tens of MB resident for nothing.
pub async fn memory_unload_model() -> Result<(), String> {
    tokio::task::spawn_blocking(embedder::unload)
        .await
        .map_err(|e| format!("memory task panicked: {e}"))
}

/// Embed and store one fact. Returns the new memory's id.
pub async fn memory_add(
    cache_dir: PathBuf,
    state: &UserDb,
    content: String,
    category: String,
    source_conversation_id: Option<String>,
    origin: Option<String>,
) -> Result<String, String> {
    let db = state.clone();
    // Anything but the one known alternative records as "extracted": the
    // background pass is the default writer, and an unrecognised value must not
    // let a row claim the user asked for it.
    let origin = match origin.as_deref() {
        Some("explicit") => "explicit",
        _ => "extracted",
    };
    on_pool_with_model(cache_dir, db, move |db, dir| {
        let vector = embed_one(&dir, &content)?;
        db.insert_memory(
            &content,
            &category,
            &vector,
            embedder::EMBEDDING_MODEL_NAME,
            source_conversation_id.as_deref(),
            origin,
            now_ms(),
        )
    })
    .await
}

/// The closest stored memory to `content`, if any is at least `threshold`
/// similar. The dedupe check extraction runs per candidate fact.
pub async fn memory_find_similar(
    cache_dir: PathBuf,
    state: &UserDb,
    content: String,
    threshold: f32,
) -> Result<Option<MemoryHit>, String> {
    let db = state.clone();
    on_pool_with_model(cache_dir, db, move |db, dir| {
        let vector = embed_one(&dir, &content)?;
        db.find_similar(&vector, embedder::EMBEDDING_MODEL_NAME, threshold, now_ms())
    })
    .await
}

/// Pairs of stored memories that read alike, most alike first: the
/// candidates for Settings → Memory's tidy-up.
pub async fn memory_similar_pairs(
    state: &UserDb,
    min_similarity: f32,
    limit: usize,
) -> Result<Vec<MemoryPair>, String> {
    let db = state.clone();
    on_pool(db, move |db| {
        db.similar_pairs(embedder::EMBEDDING_MODEL_NAME, min_similarity, limit)
    })
    .await
}

/// Merge duplicates into one: `keep_id` takes `content` (re-embedded) and
/// every id in `delete_ids` is removed.
pub async fn memory_merge(
    cache_dir: PathBuf,
    state: &UserDb,
    keep_id: String,
    delete_ids: Vec<String>,
    content: String,
) -> Result<(), String> {
    if delete_ids.contains(&keep_id) {
        return Err("the memory kept can't also be deleted".into());
    }
    let db = state.clone();
    on_pool_with_model(cache_dir, db, move |db, dir| {
        let vector = embed_one(&dir, &content)?;
        db.merge_memories(
            &keep_id,
            &delete_ids,
            &content,
            &vector,
            embedder::EMBEDDING_MODEL_NAME,
        )
    })
    .await
}

/// The user left a chat in the window: distil its new turns now rather than
/// after core's quiet delay. Async so the pass is spawned on the runtime.
pub async fn memory_extract_now(
    service: &Arc<ChatTurnService>,
    user_id: Option<&str>,
    conversation_id: String,
) -> Result<(), String> {
    service
        .memory_scheduler()
        .extract_now(user_id, &conversation_id);
    Ok(())
}

/// `user_id` switched memory off: drop their pending extraction passes, and
/// stop the one that is running if it is theirs.
pub async fn memory_extract_cancel(
    service: &Arc<ChatTurnService>,
    user_id: Option<&str>,
) -> Result<(), String> {
    service.memory_scheduler().cancel_for(user_id);
    Ok(())
}

/// Record that a memory was seen again — bumps recency and use count.
pub async fn memory_touch(state: &UserDb, id: String) -> Result<(), String> {
    let db = state.clone();
    on_pool(db, move |db| db.touch_memory(&id, now_ms())).await
}

pub async fn memory_list(
    state: &UserDb,
    offset: i64,
    limit: i64,
    filter: Option<String>,
) -> Result<Vec<MemoryMeta>, String> {
    let db = state.clone();
    on_pool(db, move |db| {
        db.list_memories(offset, limit, filter.as_deref())
    })
    .await
}

pub async fn memory_count(state: &UserDb) -> Result<i64, String> {
    let db = state.clone();
    on_pool(db, move |db| db.count_memories()).await
}

/// Edit a memory's text. Re-embeds, because the vector is the other half of
/// the same fact — leaving it stale would recall the row for the old wording
/// and then show the new one.
pub async fn memory_update(
    cache_dir: PathBuf,
    state: &UserDb,
    id: String,
    content: String,
) -> Result<bool, String> {
    let db = state.clone();
    on_pool_with_model(cache_dir, db, move |db, dir| {
        let vector = embed_one(&dir, &content)?;
        db.update_memory_content(&id, &content, &vector, embedder::EMBEDDING_MODEL_NAME)
    })
    .await
}

pub async fn memory_delete(state: &UserDb, id: String) -> Result<bool, String> {
    let db = state.clone();
    on_pool(db, move |db| db.delete_memory(&id)).await
}

pub async fn memory_delete_all(state: &UserDb) -> Result<i64, String> {
    let db = state.clone();
    on_pool(db, move |db| db.delete_all_memories()).await
}

pub async fn conversation_memory_cursor(
    state: &UserDb,
    conversation_id: String,
) -> Result<MemoryCursor, String> {
    let db = state.clone();
    on_pool(db, move |db| db.get_memory_cursor(&conversation_id)).await
}

pub async fn conversation_set_memory_enabled(
    state: &UserDb,
    conversation_id: String,
    enabled: bool,
) -> Result<(), String> {
    let db = state.clone();
    on_pool(db, move |db| {
        db.set_memory_enabled(&conversation_id, enabled)
    })
    .await
}

/// Embed a single string, failing loudly on the empty-batch case.
///
/// fastembed returns a vector per input; an empty result here would mean the
/// model silently produced nothing, and storing a zero-length embedding would
/// make the row permanently unmatchable rather than merely wrong.
fn embed_one(cache_dir: &std::path::Path, text: &str) -> Result<Vec<f32>, String> {
    let mut vectors = embedder::embed(cache_dir, &[text.to_string()])?;
    if vectors.is_empty() {
        return Err("The embedding model returned no vector.".to_string());
    }
    Ok(vectors.remove(0))
}
