//! The model a chained job runs on: its parent job's, or the stage's own
//! override (the window's `chainModel.ts`). A job created by a chain is born
//! with its model columns filled in, so it runs on the right model whoever
//! starts it.

use serde_json::Value;

use crate::db::{JobInput, JobWithSteps};

/// A job's model columns, as `jobs` stores them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ModelColumns {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub api_key_id: Option<String>,
    pub model_id: Option<String>,
    pub context_size: Option<i64>,
    pub vision_supported: Option<bool>,
    pub advanced: Option<String>,
}

/// Says whether the API key is set, never what it is.
impl std::fmt::Debug for ModelColumns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelColumns")
            .field("base_url", &self.base_url)
            .field(
                "api_key",
                &self.api_key.as_deref().map(crate::text_util::redacted),
            )
            .field("api_key_id", &self.api_key_id)
            .field("model_id", &self.model_id)
            .field("context_size", &self.context_size)
            .field("vision_supported", &self.vision_supported)
            .field("advanced", &self.advanced)
            .finish()
    }
}

impl ModelColumns {
    /// The model columns `job` runs on.
    pub fn of(job: &JobWithSteps) -> Self {
        Self {
            base_url: job.model_remote_base_url.clone(),
            api_key: job.model_remote_api_key.clone(),
            api_key_id: job.model_remote_api_key_id.clone(),
            model_id: job.model_remote_model_id.clone(),
            context_size: job.model_remote_context_size,
            vision_supported: job.model_remote_vision_supported,
            advanced: job.model_advanced.clone(),
        }
    }

    /// Put these columns on a job about to be created.
    pub fn apply(&self, input: &mut JobInput) {
        input.model_remote_base_url = self.base_url.clone();
        input.model_remote_api_key = self.api_key.clone();
        input.model_remote_api_key_id = self.api_key_id.clone();
        input.model_remote_model_id = self.model_id.clone();
        input.model_remote_context_size = self.context_size;
        input.model_remote_vision_supported = self.vision_supported;
        input.model_advanced = self.advanced.clone();
    }

    /// The columns as a chained job's config carries them
    /// (`create_model`, `chain_coding_model`), with the columns' own names.
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "model_remote_base_url": self.base_url,
            "model_remote_api_key": self.api_key,
            "model_remote_api_key_id": self.api_key_id,
            "model_remote_model_id": self.model_id,
            "model_remote_context_size": self.context_size,
            "model_remote_vision_supported": self.vision_supported,
            "model_advanced": self.advanced,
        })
    }

    /// How a stage's model reads in a hand-off line.
    pub fn describe(&self) -> String {
        self.model_id
            .clone()
            .unwrap_or_else(|| "the Settings model".into())
    }
}

fn non_empty(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// A stored override, read defensively. Anything malformed is `None` ("same
/// as this job"), never a half-filled override. An override whose URL is
/// present and null is the Settings model.
pub fn parse_chain_model(raw: &Value) -> Option<ModelColumns> {
    let r = raw.as_object()?;
    let base_url = non_empty(r.get("model_remote_base_url"));
    let model_id = non_empty(r.get("model_remote_model_id"));
    let advanced = non_empty(r.get("model_advanced"));
    if r.get("model_remote_base_url").is_some_and(Value::is_null) && model_id.is_none() {
        return Some(ModelColumns {
            advanced,
            ..ModelColumns::default()
        });
    }
    let (base_url, model_id) = (base_url?, model_id?);
    Some(ModelColumns {
        base_url: Some(base_url),
        api_key: non_empty(r.get("model_remote_api_key")),
        api_key_id: non_empty(r.get("model_remote_api_key_id")),
        model_id: Some(model_id),
        context_size: r
            .get("model_remote_context_size")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n > 0.0)
            .map(|n| n as i64),
        vision_supported: r
            .get("model_remote_vision_supported")
            .and_then(Value::as_bool),
        advanced,
    })
}

/// The model a stage runs on: its override, or the job's own.
pub fn stage_model(job: &JobWithSteps, stage_override: Option<&ModelColumns>) -> ModelColumns {
    stage_override
        .cloned()
        .unwrap_or_else(|| ModelColumns::of(job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debug_says_whether_the_api_key_is_set_never_what_it_is() {
        let columns = ModelColumns {
            api_key: Some("sk-chain-secret".into()),
            model_id: Some("qwen".into()),
            ..Default::default()
        };
        let dbg = format!("{columns:?}");
        assert!(!dbg.contains("sk-chain-secret"), "{dbg}");
        assert!(dbg.contains("<redacted>"), "{dbg}");
        assert!(dbg.contains("qwen"), "{dbg}");
        assert!(format!("{:?}", ModelColumns::default()).contains("api_key: None"));
    }

    #[test]
    fn an_override_is_whole_the_settings_model_or_nothing() {
        let full = parse_chain_model(&json!({
            "model_remote_base_url": "http://compute:3000",
            "model_remote_model_id": "qwen",
            "model_remote_context_size": 65536
        }))
        .unwrap();
        assert_eq!(full.model_id.as_deref(), Some("qwen"));
        assert_eq!(full.context_size, Some(65536));
        assert_eq!(full.describe(), "qwen");

        let settings = parse_chain_model(&json!({ "model_remote_base_url": null })).unwrap();
        assert_eq!(settings.base_url, None);
        assert_eq!(settings.describe(), "the Settings model");

        // Half an override is no override.
        assert_eq!(
            parse_chain_model(&json!({ "model_remote_base_url": "http://x" })),
            None
        );
        assert_eq!(parse_chain_model(&json!(null)), None);
    }
}
