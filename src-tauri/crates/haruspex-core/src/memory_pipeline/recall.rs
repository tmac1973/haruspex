//! Per-turn memory recall scaling `500 → 1,000` tokens and `6 → 8` hits on ≥ 64K contexts.

use crate::agent::token_estimate::estimate_tokens;
use crate::db::Database;

pub const SMALL_CTX_TOKEN_BUDGET: usize = 500;
pub const LARGE_CTX_TOKEN_BUDGET: usize = 1000;
pub const SMALL_CTX_MAX_HITS: usize = 6;
pub const LARGE_CTX_MAX_HITS: usize = 8;
pub const LARGE_CTX_THRESHOLD: u32 = 65_536;

/// Compute `(token_budget, max_hits)` scaled to the active model's context window.
pub fn recall_budget_for_context(context_size: u32) -> (usize, usize) {
    if context_size >= LARGE_CTX_THRESHOLD {
        (LARGE_CTX_TOKEN_BUDGET, LARGE_CTX_MAX_HITS)
    } else {
        (SMALL_CTX_TOKEN_BUDGET, SMALL_CTX_MAX_HITS)
    }
}

/// Recall relevant memories for `query` within the context-scaled token/hit budget.
/// Uses keyword overlap + recency ordering over stored memories (and falls back
/// gracefully to most-recent memories when no keywords match).
pub fn recall_memories_for_turn(db: &Database, query: &str, context_size: u32) -> Vec<String> {
    let (token_budget, max_hits) = recall_budget_for_context(context_size);
    let all = match db.list_memories(0, 200, None) {
        Ok(rows) => rows,
        Err(_) => return Vec::new(),
    };
    if all.is_empty() {
        return Vec::new();
    }

    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| t.len() >= 3)
        .collect();

    let mut scored: Vec<(usize, i64, String)> = all
        .into_iter()
        .map(|row| {
            let lower = row.content.to_ascii_lowercase();
            let overlap = terms.iter().filter(|t| lower.contains(t.as_str())).count();
            (overlap, row.last_seen_at, row.content)
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut selected = Vec::new();
    let mut used_tokens = 0usize;
    for (overlap, _, content) in scored {
        if selected.len() >= max_hits {
            break;
        }
        if !terms.is_empty() && overlap == 0 && !selected.is_empty() {
            break;
        }
        let cost = estimate_tokens(&content) + 4;
        if used_tokens + cost > token_budget && !selected.is_empty() {
            continue;
        }
        used_tokens += cost;
        selected.push(content);
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_budget_and_hits_at_64k_threshold() {
        assert_eq!(recall_budget_for_context(32_768), (500, 6));
        assert_eq!(recall_budget_for_context(65_536), (1000, 8));
        assert_eq!(recall_budget_for_context(131_072), (1000, 8));
    }
}
