//! The host's text embedder, which memory needs for everything it does.
//!
//! Core has no embedding model of its own: the app runs one on the CPU
//! (`src-tauri/src/memory/embedder.rs`) and hands it to core at start-up
//! (`HaruspexCore::set_memory_embedder`). A core with none, or whose model is
//! not on disk, has memory off: no recall, no extraction, and `remember_this`
//! is neither offered nor run.

use std::sync::{Arc, RwLock};

use crate::db::Database;
use crate::settings::{get_section_value, SettingsSection};

/// Turns text into vectors for storing and searching memories.
///
/// Every method may block (a file check, ONNX inference): call them from
/// `spawn_blocking`, as [`embed_one`] does.
pub trait MemoryEmbedder: Send + Sync {
    /// Written to each memory it embeds, and matched on at search time, so
    /// vectors from two models are never compared.
    fn model_name(&self) -> &str;
    /// Whether the model is on disk. Never downloads.
    fn available(&self) -> bool;
    /// One vector per text, in order.
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
}

/// Where a core keeps its embedder. Shared with the `remember_this` tool,
/// which has no other way to reach core.
pub type MemoryEmbedderSlot = Arc<RwLock<Option<Arc<dyn MemoryEmbedder>>>>;

/// The embedder in `slot`, if one was set.
pub fn embedder_in(slot: &MemoryEmbedderSlot) -> Option<Arc<dyn MemoryEmbedder>> {
    match slot.read() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// Settings → Memory's switch. On when never saved, as in the window.
pub fn memory_enabled_setting(db: &Database) -> bool {
    get_section_value(db, SettingsSection::Integrations)
        .ok()
        .flatten()
        .and_then(|v| v.get("memoryEnabled").and_then(|b| b.as_bool()))
        .unwrap_or(true)
}

/// The embedder, when memory should do anything right now: the switch is on,
/// an embedder is set, and its model is on disk. The window's
/// `memoryActive()`.
pub fn active_embedder(
    db: &Database,
    slot: &MemoryEmbedderSlot,
) -> Option<Arc<dyn MemoryEmbedder>> {
    if !memory_enabled_setting(db) {
        return None;
    }
    embedder_in(slot).filter(|e| e.available())
}

/// Embed one text off the async runtime.
pub async fn embed_one(
    embedder: Arc<dyn MemoryEmbedder>,
    text: String,
) -> Result<Vec<f32>, String> {
    let mut vectors = tokio::task::spawn_blocking(move || embedder.embed(&[text]))
        .await
        .map_err(|e| format!("embedding task panicked: {e}"))??;
    if vectors.is_empty() {
        // A zero-length vector would make the row unmatchable forever.
        return Err("The embedding model returned no vector.".to_string());
    }
    Ok(vectors.remove(0))
}
