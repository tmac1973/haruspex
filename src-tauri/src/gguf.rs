//! Minimal, zero-dependency GGUF v2/v3 header metadata reader.
//!
//! Reads only the header and key-value metadata pairs (never tensor weights),
//! finishing in under a millisecond even on 30+ GB files. Used to derive
//! real KV-cache-per-token, native context length, and bundled MTP support
//! for user-imported GGUFs (and any new catalog models) without hand-coding
//! every model's geometry.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

const GGUF_MAGIC: [u8; 4] = *b"GGUF";
/// Guard against corrupted/malicious files declaring huge strings or KV counts.
const MAX_KV_COUNT: u64 = 16_384;
const MAX_STRING_LEN: u64 = 1024 * 1024;
const MAX_ARRAY_LEN: u64 = 1_048_576;

/// Relevant architectural fields extracted from a GGUF file's header.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GgufMetadata {
    pub architecture: Option<String>,
    pub block_count: Option<u32>,
    pub head_count: Option<u32>,
    pub head_count_kv: Option<u32>,
    pub embedding_length: Option<u32>,
    pub key_length: Option<u32>,
    pub value_length: Option<u32>,
    pub context_length: Option<u32>,
    pub expert_count: Option<u32>,
    /// Hybrid linear-attention models (e.g. Qwen 3.5/3.6/3.8) keep full KV
    /// attention only every Nth layer.
    pub full_attention_interval: Option<u32>,
    /// Non-zero when the GGUF bundles Multi-Token Prediction heads.
    pub nextn_predict_layers: Option<u32>,
}

impl GgufMetadata {
    /// Whether the GGUF declares bundled MTP (next-N prediction) heads.
    pub fn has_mtp(&self) -> bool {
        self.nextn_predict_layers.unwrap_or(0) > 0
    }

    /// Estimated KV cache bytes per token at `q8_0` (`34/32` bytes/element),
    /// or `None` if essential geometry keys are absent.
    pub fn kv_bytes_per_token_q8(&self) -> Option<u64> {
        let blocks = self.block_count? as u64;
        let kv_heads = self.head_count_kv? as u64;
        if blocks == 0 || kv_heads == 0 {
            return None;
        }
        let k_dim = match self.key_length {
            Some(k) if k > 0 => k as u64,
            _ => {
                let emb = self.embedding_length? as u64;
                let heads = self.head_count? as u64;
                if emb == 0 || heads == 0 {
                    return None;
                }
                emb / heads
            }
        };
        let v_dim = self
            .value_length
            .filter(|&v| v > 0)
            .map(|v| v as u64)
            .unwrap_or(k_dim);

        let full_attn_layers = match self.full_attention_interval {
            Some(interval) if interval > 1 => (blocks / interval as u64).max(1),
            _ => blocks,
        };

        // q8_0 stores 32 elements in 34 bytes (2-byte f16 scale + 32 i8 quants).
        let elements_per_token = full_attn_layers
            .checked_mul(kv_heads)?
            .checked_mul(k_dim + v_dim)?;
        Some(elements_per_token.saturating_mul(34) / 32)
    }

    /// Short human-readable summary for an imported model card.
    pub fn summary_description(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(arch) = &self.architecture {
            parts.push(arch.clone());
        }
        if let Some(experts) = self.expert_count.filter(|&e| e > 1) {
            parts.push(format!("{experts}-expert MoE"));
        }
        if let Some(ctx) = self.context_length.filter(|&c| c >= 1024) {
            parts.push(format!("{}K max ctx", ctx / 1024));
        }
        if parts.is_empty() {
            "Imported model".to_string()
        } else {
            format!("Imported model ({})", parts.join(", "))
        }
    }
}

/// Read GGUF header metadata from `path`. Returns `None` on I/O errors or
/// invalid/unsupported headers rather than failing model discovery.
pub fn read_metadata(path: &Path) -> Option<GgufMetadata> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    parse_metadata(&mut reader).ok()
}

/// Parse GGUF v2/v3 header metadata from any `Read` stream.
pub fn parse_metadata<R: Read>(r: &mut R) -> Result<GgufMetadata, String> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if magic != GGUF_MAGIC {
        return Err("invalid GGUF magic".to_string());
    }
    let version = read_u32(r)?;
    if version != 2 && version != 3 {
        return Err(format!("unsupported GGUF version {version}"));
    }
    let _tensor_count = read_u64(r)?;
    let kv_count = read_u64(r)?;
    if kv_count > MAX_KV_COUNT {
        return Err(format!("excessive GGUF metadata count {kv_count}"));
    }

    let mut meta = GgufMetadata::default();
    let mut deferred_u32: Vec<(String, u32)> = Vec::new();

    for _ in 0..kv_count {
        let key = read_string(r)?;
        let vtype = read_u32(r)?;
        if key == "general.architecture" && vtype == 8 {
            meta.architecture = Some(read_string(r)?);
        } else if let Some(val) = read_or_skip_u32(r, vtype)? {
            if is_interesting_suffix(&key) {
                deferred_u32.push((key, val));
            }
        }
    }

    // Apply architecture-prefixed keys once `general.architecture` is known
    // (GGUF does not guarantee key ordering).
    let prefix = meta
        .architecture
        .as_deref()
        .map(|a| format!("{a}."))
        .unwrap_or_default();
    for (key, val) in deferred_u32 {
        let suffix = if !prefix.is_empty() && key.starts_with(&prefix) {
            &key[prefix.len()..]
        } else if let Some((_, rest)) = key.split_once('.') {
            rest
        } else {
            continue;
        };
        match suffix {
            "block_count" => meta.block_count = Some(val),
            "attention.head_count" => meta.head_count = Some(val),
            "attention.head_count_kv" => meta.head_count_kv = Some(val),
            "embedding_length" => meta.embedding_length = Some(val),
            "attention.key_length" => meta.key_length = Some(val),
            "attention.value_length" => meta.value_length = Some(val),
            "context_length" => meta.context_length = Some(val),
            "expert_count" => meta.expert_count = Some(val),
            "full_attention_interval" => meta.full_attention_interval = Some(val),
            "nextn_predict_layers" => meta.nextn_predict_layers = Some(val),
            _ => {}
        }
    }

    Ok(meta)
}

fn is_interesting_suffix(key: &str) -> bool {
    matches!(
        key.split_once('.').map(|(_, rest)| rest),
        Some(
            "block_count"
                | "attention.head_count"
                | "attention.head_count_kv"
                | "embedding_length"
                | "attention.key_length"
                | "attention.value_length"
                | "context_length"
                | "expert_count"
                | "full_attention_interval"
                | "nextn_predict_layers"
        )
    )
}

/// Read a scalar integer as `u32` when possible, otherwise skip the value.
fn read_or_skip_u32<R: Read>(r: &mut R, vtype: u32) -> Result<Option<u32>, String> {
    match vtype {
        0 => Ok(Some(read_u8(r)? as u32)),                // UINT8
        1 => Ok(u32::try_from(read_u8(r)? as i8).ok()),   // INT8
        2 => Ok(Some(read_u16(r)? as u32)),               // UINT16
        3 => Ok(u32::try_from(read_u16(r)? as i16).ok()), // INT16
        4 => Ok(Some(read_u32(r)?)),                      // UINT32
        5 => Ok(u32::try_from(read_u32(r)? as i32).ok()), // INT32
        6 => {
            skip_bytes(r, 4)?;
            Ok(None)
        } // FLOAT32
        7 => {
            skip_bytes(r, 1)?;
            Ok(None)
        } // BOOL
        8 => {
            skip_string(r)?;
            Ok(None)
        } // STRING
        9 => {
            // ARRAY: elem_type (u32) + count (u64) + elements
            let elem_type = read_u32(r)?;
            let count = read_u64(r)?;
            if count > MAX_ARRAY_LEN {
                return Err(format!("excessive GGUF array length {count}"));
            }
            skip_array(r, elem_type, count)?;
            Ok(None)
        }
        10 => Ok(u32::try_from(read_u64(r)?).ok()), // UINT64
        11 => Ok(u32::try_from(read_u64(r)? as i64).ok()), // INT64
        12 => {
            skip_bytes(r, 8)?;
            Ok(None)
        } // FLOAT64
        other => Err(format!("unknown GGUF value type {other}")),
    }
}

fn fixed_elem_size(vtype: u32) -> Option<u64> {
    match vtype {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn skip_array<R: Read>(r: &mut R, elem_type: u32, count: u64) -> Result<(), String> {
    if let Some(sz) = fixed_elem_size(elem_type) {
        let total = count
            .checked_mul(sz)
            .ok_or_else(|| "GGUF array byte size overflow".to_string())?;
        return skip_bytes(r, total);
    }
    for _ in 0..count {
        read_or_skip_u32(r, elem_type)?;
    }
    Ok(())
}

fn read_u8<R: Read>(r: &mut R) -> Result<u8, String> {
    let mut buf = [0u8; 1];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf[0])
}

fn read_u16<R: Read>(r: &mut R) -> Result<u16, String> {
    let mut buf = [0u8; 2];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u16::from_le_bytes(buf))
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64<R: Read>(r: &mut R) -> Result<u64, String> {
    let mut buf = [0u8; 8];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(buf))
}

fn read_string<R: Read>(r: &mut R) -> Result<String, String> {
    let len = read_u64(r)?;
    if len > MAX_STRING_LEN {
        return Err(format!("excessive GGUF string length {len}"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    String::from_utf8(buf).map_err(|e| e.to_string())
}

fn skip_string<R: Read>(r: &mut R) -> Result<(), String> {
    let len = read_u64(r)?;
    if len > MAX_STRING_LEN * 16 {
        return Err(format!("excessive GGUF string length {len}"));
    }
    skip_bytes(r, len)
}

fn skip_bytes<R: Read>(r: &mut R, mut remaining: u64) -> Result<(), String> {
    let mut scratch = [0u8; 4096];
    while remaining > 0 {
        let n = remaining.min(scratch.len() as u64) as usize;
        r.read_exact(&mut scratch[..n]).map_err(|e| e.to_string())?;
        remaining -= n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn push_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn push_kv_str(out: &mut Vec<u8>, key: &str, val: &str) {
        push_str(out, key);
        out.extend_from_slice(&8u32.to_le_bytes());
        push_str(out, val);
    }

    fn push_kv_u32(out: &mut Vec<u8>, key: &str, val: u32) {
        push_str(out, key);
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&val.to_le_bytes());
    }

    fn push_kv_str_array(out: &mut Vec<u8>, key: &str, vals: &[&str]) {
        push_str(out, key);
        out.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
        out.extend_from_slice(&8u32.to_le_bytes()); // STRING
        out.extend_from_slice(&(vals.len() as u64).to_le_bytes());
        for v in vals {
            push_str(out, v);
        }
    }

    #[test]
    fn parses_dense_transformer_and_computes_kv_per_token() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&GGUF_MAGIC);
        buf.extend_from_slice(&3u32.to_le_bytes()); // v3
        buf.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
        buf.extend_from_slice(&7u64.to_le_bytes()); // kv_count

        push_kv_str(&mut buf, "general.architecture", "qwen3");
        push_kv_u32(&mut buf, "qwen3.block_count", 64);
        push_kv_u32(&mut buf, "qwen3.attention.head_count", 64);
        push_kv_u32(&mut buf, "qwen3.attention.head_count_kv", 8);
        push_kv_u32(&mut buf, "qwen3.attention.key_length", 128);
        push_kv_u32(&mut buf, "qwen3.context_length", 131_072);
        push_kv_str_array(&mut buf, "tokenizer.ggml.tokens", &["a", "b", "c"]);

        let meta = parse_metadata(&mut Cursor::new(buf)).unwrap();
        assert_eq!(meta.architecture.as_deref(), Some("qwen3"));
        assert_eq!(meta.context_length, Some(131_072));
        assert!(!meta.has_mtp());
        // 64 * 8 * (128 + 128) * 34 / 32 = 139_264
        assert_eq!(meta.kv_bytes_per_token_q8(), Some(139_264));
        assert_eq!(
            meta.summary_description(),
            "Imported model (qwen3, 128K max ctx)"
        );
    }

    #[test]
    fn parses_hybrid_attention_and_bundled_mtp() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&GGUF_MAGIC);
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&7u64.to_le_bytes());

        // Put keys before general.architecture to verify order independence.
        push_kv_u32(&mut buf, "qwen35.block_count", 64);
        push_kv_u32(&mut buf, "qwen35.full_attention_interval", 4);
        push_kv_u32(&mut buf, "qwen35.attention.head_count_kv", 4);
        push_kv_u32(&mut buf, "qwen35.attention.key_length", 256);
        push_kv_u32(&mut buf, "qwen35.nextn_predict_layers", 1);
        push_kv_u32(&mut buf, "qwen35.expert_count", 128);
        push_kv_str(&mut buf, "general.architecture", "qwen35");

        let meta = parse_metadata(&mut Cursor::new(buf)).unwrap();
        assert!(meta.has_mtp());
        // 16 full-attention layers * 4 kv heads * 512 (K+V) * 34 / 32 = 34_816
        assert_eq!(meta.kv_bytes_per_token_q8(), Some(34_816));
        assert_eq!(
            meta.summary_description(),
            "Imported model (qwen35, 128-expert MoE)"
        );
    }

    #[test]
    fn rejects_invalid_magic() {
        let err = parse_metadata(&mut Cursor::new(b"NOPE1234")).unwrap_err();
        assert!(err.contains("magic"));
    }
}
