//! Pure vector math helpers for embedding storage and similarity search.
//!
//! Lives inside `db` so `db::memories` and `db::notebook_semantic` can encode,
//! decode, and score embeddings without depending upward on `crate::memory`.

/// Encode a vector for an `embedding` BLOB column (little-endian f32, no header).
pub fn encode_embedding(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

/// Decode an `embedding` BLOB, returning `None` if empty or not a whole number of f32s.
pub fn decode_embedding(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
    )
}

/// Cosine similarity, or `None` for mismatched or zero-magnitude vectors.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    if norm_a <= 0.0 || norm_b <= 0.0 {
        return None;
    }
    Some(dot / (norm_a.sqrt() * norm_b.sqrt()))
}

pub(crate) const DAY_MS: f64 = 86_400_000.0;
const RECENCY_HALF_LIFE_DAYS: f64 = 90.0;
const RECENCY_FLOOR: f64 = 0.5;

/// How much a memory's age discounts its similarity score (decays from 1.0 to 0.5
/// with a 90-day half-life on `last_seen_at`).
pub fn recency_factor(last_seen_at_ms: i64, now_ms: i64) -> f32 {
    let age_days = ((now_ms - last_seen_at_ms) as f64 / DAY_MS).max(0.0);
    let decayed = 0.5f64.powf(age_days / RECENCY_HALF_LIFE_DAYS);
    (RECENCY_FLOOR + (1.0 - RECENCY_FLOOR) * decayed) as f32
}
