//! Memory recall, post-turn background extraction, duplicate grouping, and scheduling.

pub mod dedupe;
pub mod extraction;
pub mod recall;
pub mod scheduler;

pub use dedupe::{find_exact_duplicate_groups, is_duplicate_fact, normalize_fact};
pub use extraction::{extract_and_store_memories, parse_extracted_facts};
pub use recall::{recall_budget_for_context, recall_memories_for_turn};
pub use scheduler::MemoryExtractionScheduler;
