//! Normalized duplicate grouping for stored memories.

use std::collections::HashMap;

use crate::db::MemoryMeta;

pub fn normalize_fact(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Group memories whose normalized text matches, returning only groups with 2+ items.
pub fn find_exact_duplicate_groups(memories: &[MemoryMeta]) -> Vec<Vec<String>> {
    let mut buckets: HashMap<String, Vec<String>> = HashMap::new();
    for m in memories {
        let key = normalize_fact(&m.content);
        if !key.is_empty() {
            buckets.entry(key).or_default().push(m.id.clone());
        }
    }
    let mut groups: Vec<Vec<String>> = buckets.into_values().filter(|ids| ids.len() >= 2).collect();
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    groups
}

/// True if `candidate` duplicates any existing memory (case/whitespace-insensitive).
pub fn is_duplicate_fact(candidate: &str, existing: &[MemoryMeta]) -> bool {
    let norm = normalize_fact(candidate);
    if norm.is_empty() {
        return true;
    }
    existing.iter().any(|m| normalize_fact(&m.content) == norm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, content: &str) -> MemoryMeta {
        MemoryMeta {
            id: id.into(),
            content: content.into(),
            category: "fact".into(),
            origin: "extracted".into(),
            source_conversation_id: None,
            source_title: None,
            created_at: 0,
            last_seen_at: 0,
            use_count: 0,
        }
    }

    #[test]
    fn groups_normalized_duplicates() {
        let rows = vec![
            meta("1", "User prefers Rust"),
            meta("2", "  user   prefers rust "),
            meta("3", "Uses Linux"),
        ];
        let groups = find_exact_duplicate_groups(&rows);
        assert_eq!(groups, vec![vec!["1".to_string(), "2".to_string()]]);
    }
}
