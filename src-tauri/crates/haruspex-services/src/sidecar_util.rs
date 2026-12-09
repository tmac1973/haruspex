//! What every sidecar and MCP server shares with no Tauri in it: its
//! lifecycle status and its log ring buffer. The desktop app's
//! `sidecar_util` re-exports these and adds spawning and health checks.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Maximum entries kept in a sidecar's in-memory log ring buffer.
/// Constant rather than parameter because every consumer agreed on
/// 1000 before this consolidation.
pub const LOG_RING_BUFFER_SIZE: usize = 1000;

/// Unified lifecycle state for every sidecar.
///
/// Serialized with `#[serde(tag = "type", content = "message")]` so the
/// frontend can pattern-match by `payload.type === "Ready"` for unit
/// variants and `payload.type === "Error"` + `payload.message` for the
/// failure variant. `MicButton.svelte` and `llamaServer.svelte.ts` consume
/// this shape directly.
#[derive(Clone, Debug, Serialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "type", content = "message")]
pub enum SidecarStatus {
    Stopped,
    Starting,
    Ready,
    Error(String),
}

pub type LogBuffer = Arc<Mutex<VecDeque<String>>>;

pub fn new_log_buffer() -> LogBuffer {
    Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_BUFFER_SIZE)))
}

/// Snapshot a sidecar's log ring buffer for the UI's log viewer.
pub async fn snapshot_logs(buf: &LogBuffer) -> Vec<String> {
    buf.lock().await.iter().cloned().collect()
}

/// Clear a sidecar's log ring buffer.
pub async fn clear_logs(buf: &LogBuffer) {
    buf.lock().await.clear();
}

/// Strip ANSI escape sequences (color codes, cursor moves) from a log
/// line so the UI's log viewer doesn't render `[31m...[0m` literally.
pub fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for esc_c in chars.by_ref() {
                if esc_c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Append a log line to the ring buffer, evicting the oldest entry when
/// at capacity. ANSI is stripped on the way in.
pub fn push_log(buffer: &mut VecDeque<String>, line: &str) {
    if buffer.len() >= LOG_RING_BUFFER_SIZE {
        buffer.pop_front();
    }
    buffer.push_back(strip_ansi(line));
}
