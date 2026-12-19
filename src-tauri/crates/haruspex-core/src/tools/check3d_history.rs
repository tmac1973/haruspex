//! The last `check_3d` of each file, so the next check can say what changed.
//!
//! `check_3d` runs in the window, the main window or a headless browser
//! (services' `host_tools::check3d`), and none of them outlives a call in
//! every case. So the registry keeps the history: before a call it hands the
//! tool the last snapshot of the same file in the same session (a job run's
//! turns share one session id) under [`HISTORY_ARG`]; the tool says what
//! changed and puts the new snapshot on its reply's last line, after
//! [`STATE_MARKER`], which is taken off here before anything else reads the
//! reply. The snapshot itself is the tool's (`3d_model_checker_core`'s `glb/checkDiff.ts`):
//! this only stores it.
//!
//! A failed check sends no snapshot, so the next one compares with the last
//! that passed. At most [`MAX_ENTRIES`] files are remembered, the oldest
//! forgotten first; nothing is kept across restarts.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;

use crate::tools::delegates::ToolOutput;

/// The tool this history is for.
pub const TOOL: &str = "check_3d";

/// The argument the last snapshot goes under (`HISTORY_ARG` in
/// `3d_model_checker_core`'s `three/call.ts`): null when there is none yet.
pub const HISTORY_ARG: &str = "__haruspex_last_check";

/// What the snapshot line starts with (`STATE_MARKER` in `call.ts`).
pub const STATE_MARKER: &str = "\n[check_3d state] ";

/// How many files are remembered across all sessions.
pub const MAX_ENTRIES: usize = 64;

/// A snapshot longer than this is not kept.
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;

/// The last check of each file, newest last.
#[derive(Default)]
pub struct Check3dHistory {
    entries: Mutex<VecDeque<(String, Value)>>,
}

/// The key for a call: its session, and its `path` resolved against the
/// turn's folder. None for a call that isn't a turn's own check (`verdict`)
/// or has no path.
pub fn key_of(session_id: &str, workdir: Option<&Path>, args: &Value) -> Option<String> {
    if args.get("verdict").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let path = args.get("path").and_then(Value::as_str)?.trim();
    if path.is_empty() {
        return None;
    }
    let resolved = match workdir {
        Some(dir) if Path::new(path).is_relative() => dir
            .join(path.trim_start_matches("./"))
            .to_string_lossy()
            .into_owned(),
        _ => path.to_string(),
    };
    Some(format!("{session_id}\u{0}{resolved}"))
}

impl Check3dHistory {
    /// Put the last snapshot for `key` (or null) into `args`.
    pub fn before(&self, key: &str, args: &mut Value) {
        let Some(map) = args.as_object_mut() else {
            return;
        };
        let last = self
            .entries
            .lock()
            .ok()
            .and_then(|e| e.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()))
            .unwrap_or(Value::Null);
        map.insert(HISTORY_ARG.into(), last);
    }

    /// Take the snapshot line off `output` and keep it for `key`.
    pub fn after(&self, key: &str, output: &mut ToolOutput) {
        let Some(at) = output.content.rfind(STATE_MARKER) else {
            return;
        };
        let line = output.content[at + STATE_MARKER.len()..].to_string();
        output.content.truncate(at);
        if output.is_error || line.len() > MAX_SNAPSHOT_BYTES {
            return;
        }
        let Ok(snapshot) = serde_json::from_str::<Value>(line.trim()) else {
            return;
        };
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.retain(|(k, _)| k != key);
        entries.push_back((key.to_string(), snapshot));
        while entries.len() > MAX_ENTRIES {
            entries.pop_front();
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn reply(text: &str) -> ToolOutput {
        ToolOutput::ok(text)
    }

    #[test]
    fn hands_back_the_last_snapshot_of_the_same_file() {
        let h = Check3dHistory::default();
        let dir = PathBuf::from("/p");
        let key = key_of("s", Some(&dir), &json!({ "path": "assets/a.js" })).unwrap();
        let mut args = json!({ "path": "assets/a.js" });
        h.before(&key, &mut args);
        assert_eq!(args[HISTORY_ARG], Value::Null);

        let mut out = reply(&format!("Wrote assets/a.glb.{STATE_MARKER}{{\"v\":1}}"));
        h.after(&key, &mut out);
        assert_eq!(out.content, "Wrote assets/a.glb.");

        let same = key_of("s", Some(&dir), &json!({ "path": "./assets/a.js" })).unwrap();
        let mut args = json!({ "path": "./assets/a.js" });
        h.before(&same, &mut args);
        assert_eq!(args[HISTORY_ARG], json!({ "v": 1 }));
    }

    #[test]
    fn keeps_sessions_and_files_apart() {
        let dir = PathBuf::from("/p");
        let a = key_of("s", Some(&dir), &json!({ "path": "a.js" }));
        assert_ne!(a, key_of("t", Some(&dir), &json!({ "path": "a.js" })));
        assert_ne!(a, key_of("s", Some(&dir), &json!({ "path": "b.js" })));
    }

    #[test]
    fn a_verdict_or_a_pathless_call_has_no_history() {
        assert!(key_of("s", None, &json!({ "path": "a.js", "verdict": true })).is_none());
        assert!(key_of("s", None, &json!({})).is_none());
    }

    #[test]
    fn a_reply_without_a_snapshot_keeps_the_last_one() {
        let h = Check3dHistory::default();
        let mut out = reply(&format!("ok{STATE_MARKER}{{\"v\":1}}"));
        h.after("k", &mut out);
        let mut failed = reply("Build failed.");
        h.after("k", &mut failed);
        assert_eq!(failed.content, "Build failed.");
        let mut args = json!({});
        h.before("k", &mut args);
        assert_eq!(args[HISTORY_ARG], json!({ "v": 1 }));
    }

    #[test]
    fn forgets_the_oldest_past_the_limit() {
        let h = Check3dHistory::default();
        for i in 0..MAX_ENTRIES + 5 {
            let mut out = reply(&format!("ok{STATE_MARKER}{{\"i\":{i}}}"));
            h.after(&format!("k{i}"), &mut out);
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        let mut args = json!({});
        h.before("k0", &mut args);
        assert_eq!(args[HISTORY_ARG], Value::Null);
        h.before(&format!("k{}", MAX_ENTRIES + 4), &mut args);
        assert_eq!(args[HISTORY_ARG], json!({ "i": MAX_ENTRIES + 4 }));
    }

    #[test]
    fn a_bad_snapshot_is_dropped_but_still_taken_off() {
        let h = Check3dHistory::default();
        let mut out = reply(&format!("ok{STATE_MARKER}not json"));
        h.after("k", &mut out);
        assert_eq!(out.content, "ok");
        assert_eq!(h.len(), 0);
    }
}
