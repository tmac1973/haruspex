//! Agentic memory: on-device embeddings and the vector maths around them.
//!
//! Deliberately free of `db` imports. The dependency runs one way — `db` may
//! call `memory`, never the reverse — the same direction `proxy`/`StatSink`
//! established, so the embedder stays testable without a database and the
//! schema stays ignorant of ONNX.
//!
//! See `plan/archive/agentic-memory/phase-01-rust-memory-core.md`.

pub mod commands;
pub mod embedder;
pub mod host;

/// Dimensionality of BGE-small-en-v1.5, the model `embedder` loads.
///
/// Nothing in the storage path asserts this — a vector is stored and compared
/// at whatever width it arrives with, so the schema survives a model swap.
/// It exists for the tests that check the real model produces what we think,
/// and as the number to compare against when one is chosen later.
#[allow(dead_code)]
pub const EMBEDDING_DIM: usize = 384;

#[allow(unused_imports)]
pub use crate::db::vector::{
    cosine_similarity, decode_embedding, encode_embedding, recency_factor,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::vector::DAY_MS;

    #[test]
    fn blob_codec_round_trips() {
        let v = vec![0.0, 1.0, -1.0, 0.5, f32::MIN_POSITIVE];
        assert_eq!(decode_embedding(&encode_embedding(&v)), Some(v));
    }

    #[test]
    fn decode_rejects_a_truncated_blob() {
        // Silently decoding to a shorter vector would score it against
        // everything as though it were simply a different fact.
        assert_eq!(decode_embedding(&[0u8; 6]), None);
        assert_eq!(decode_embedding(&[]), None);
    }

    #[test]
    fn cosine_is_one_for_identical_and_zero_for_orthogonal() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![0.0, 1.0, 0.0];
        assert!((cosine_similarity(&a, &a).unwrap() - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&a, &b).unwrap().abs() < 1e-6);
    }

    #[test]
    fn cosine_ignores_magnitude() {
        let a = vec![1.0, 2.0, 3.0];
        let scaled = vec![10.0, 20.0, 30.0];
        assert!((cosine_similarity(&a, &scaled).unwrap() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cosine_is_none_rather_than_zero_for_uncomparable_input() {
        // 0.0 means "unrelated", which a min-score filter treats as a real
        // answer — corrupt rows must be distinguishable from irrelevant ones.
        assert_eq!(cosine_similarity(&[1.0, 0.0], &[1.0, 0.0, 0.0]), None);
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 0.0]), None);
        assert_eq!(cosine_similarity(&[], &[]), None);
    }

    #[test]
    fn recency_starts_at_one_and_decays_to_the_floor() {
        let now = 1_700_000_000_000i64;
        assert!((recency_factor(now, now) - 1.0).abs() < 1e-6);

        let half_life = now - (90.0 * DAY_MS) as i64;
        assert!((recency_factor(half_life, now) - 0.75).abs() < 1e-3);

        let ancient = now - (10_000.0 * DAY_MS) as i64;
        assert!((recency_factor(ancient, now) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn recency_never_exceeds_one_for_a_future_timestamp() {
        // Clock skew across a restore or a timezone change must not let a
        // memory score above its own similarity.
        let now = 1_700_000_000_000i64;
        assert!(recency_factor(now + 5 * DAY_MS as i64, now) <= 1.0);
    }
}
