//! The result shape of the unported pipelines (#1541): a summary, a markdown
//! report and a list of items. The pipelines the runner owns store what their
//! TypeScript counterparts store instead (a digest's `{ "items": [...] }`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One entry of [`JobRunOutput::items`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOutputItem {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub summary: String,
}

impl JobOutputItem {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// What an unported pipeline returns; the runner stores it as the run's result.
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
