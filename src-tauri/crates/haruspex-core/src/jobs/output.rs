//! Structured job run output persistence (result JSON + optional notebook output).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Database;

/// Canonical JSON payload stored in `job_runs.result_json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRunOutput {
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub markdown: String,
    #[serde(default)]
    pub items: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notebook_id: Option<String>,
}

impl JobRunOutput {
    pub fn persist(&self, db: &Database, run_id: i64) -> Result<(), String> {
        let json = serde_json::to_string(self)
            .map_err(|e| format!("Failed to serialize job run output: {e}"))?;
        db.set_run_result(run_id, &json)
    }
}
