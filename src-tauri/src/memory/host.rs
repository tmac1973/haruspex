//! The app's embedder, handed to `haruspex-core` at start-up so core's
//! recall, extraction and `remember_this` can embed (`set_memory_embedder`).

use std::path::{Path, PathBuf};

use haruspex_core::memory_pipeline::MemoryEmbedder;

use crate::memory::embedder;

pub struct AppMemoryEmbedder {
    cache_dir: PathBuf,
}

impl AppMemoryEmbedder {
    pub fn new(app_data_dir: &Path) -> Self {
        Self {
            cache_dir: embedder::cache_dir(app_data_dir),
        }
    }
}

impl MemoryEmbedder for AppMemoryEmbedder {
    fn model_name(&self) -> &str {
        embedder::EMBEDDING_MODEL_NAME
    }

    fn available(&self) -> bool {
        embedder::model_present(&self.cache_dir)
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        embedder::embed(&self.cache_dir, texts)
    }
}
