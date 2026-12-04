//! Post-turn memory extraction (`thinking_enabled: false`) with deduplication.

use std::sync::Arc;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::agent::AgentTurnConfig;
use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::dedupe::is_duplicate_fact;
use crate::time_util::now_ms;
use crate::tools::HeadlessInteractionDelegate;

const EXTRACTION_SYSTEM_PROMPT: &str = r#"Extract durable personal facts, preferences, or project conventions worth remembering across future conversations.
Return ONLY a JSON array of objects: [{"content": "...", "category": "preference|fact|project"}].
Return [] if nothing durable should be remembered. Do not include transient chatter or secrets."#;

#[derive(Deserialize)]
struct ExtractedFact {
    content: String,
    #[serde(default = "default_category")]
    category: String,
}

fn default_category() -> String {
    "fact".into()
}

/// Parse a JSON array of extracted memory facts (tolerating surrounding markdown fences).
pub fn parse_extracted_facts(raw: &str) -> Vec<(String, String)> {
    let trimmed = raw.trim();
    let json_slice = if let (Some(start), Some(end)) = (trimmed.find('['), trimmed.rfind(']')) {
        &trimmed[start..=end]
    } else {
        return Vec::new();
    };
    let parsed: Vec<ExtractedFact> = match serde_json::from_str(json_slice) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    parsed
        .into_iter()
        .filter_map(|f| {
            let c = f.content.trim().to_string();
            if c.is_empty() {
                None
            } else {
                Some((c, f.category))
            }
        })
        .collect()
}

/// Run a non-thinking extraction turn over `transcript`, deduplicate against
/// existing memories, and persist new facts to SQLite. Returns number inserted.
pub async fn extract_and_store_memories(
    core: &HaruspexCore,
    conversation_id: &str,
    transcript: &str,
    descriptor: BackendDescriptor,
    cancel: CancellationToken,
) -> Result<usize, String> {
    let mut cfg = AgentTurnConfig::new(
        format!("mem-extract-{conversation_id}"),
        format!("mem-extract-{conversation_id}-{}", now_ms()),
        descriptor,
    );
    // Extraction runs with thinking disabled to stay fast and cheap.
    cfg.thinking_enabled = false;
    cfg.max_iterations = Some(1);
    cfg.max_response_tokens = 1024;
    cfg.override_tools = Some(Vec::new());

    let res = core
        .run_ephemeral(
            cfg,
            EXTRACTION_SYSTEM_PROMPT,
            transcript,
            Arc::new(HeadlessInteractionDelegate),
            None,
            cancel,
        )
        .await
        .map_err(|e| e.to_string())?;

    let candidates = parse_extracted_facts(&res.final_answer);
    if candidates.is_empty() {
        return Ok(0);
    }

    let existing = core.db.list_memories(0, 500, None)?;
    let now = now_ms();
    let mut inserted = 0usize;
    for (content, category) in candidates {
        let scrubbed = core.redactor.redact(&content);
        if is_duplicate_fact(&scrubbed, &existing) {
            continue;
        }
        core.db.insert_memory(
            &scrubbed,
            &category,
            &[],
            "none",
            Some(conversation_id),
            "extracted",
            now,
        )?;
        inserted += 1;
    }
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extracted_facts_from_fenced_json() {
        let raw = "```json\n[{\"content\":\"Prefers tabs\",\"category\":\"preference\"}]\n```";
        let facts = parse_extracted_facts(raw);
        assert_eq!(facts, vec![("Prefers tabs".into(), "preference".into())]);
    }
}
