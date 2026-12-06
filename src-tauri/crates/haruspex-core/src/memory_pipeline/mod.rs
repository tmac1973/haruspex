//! Agentic memory: per-turn recall, the post-turn extraction pass with its
//! duplicate review, and when that pass runs. Everything embeds through the
//! host's [`MemoryEmbedder`]; with none, memory is off.

pub mod extraction;
pub mod prompts;
pub mod recall;
pub mod scheduler;

pub use crate::memory_embedder::{
    active_embedder, memory_enabled_setting, MemoryEmbedder, MemoryEmbedderSlot,
};
pub use extraction::{extract_memories, ExtractionResult, ExtractionSkip};
pub use recall::{recall_for_turn, render_memory_section, RecalledMemory};
pub use scheduler::MemoryExtractionScheduler;
