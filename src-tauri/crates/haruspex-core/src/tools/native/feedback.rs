//! Native headless `haruspex_feedback` tool writing monthly JSONL reports
//! directly to `<data_dir>/agent_feedback/YYYY-MM.jsonl` (matching
//! `src-tauri/src/agent_feedback.rs` without requiring a live Desktop WebView).

use std::io::Write;
use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::inference::BackendDescriptor;
use crate::settings::{get_section_value, SettingsSection};
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile,
};

pub(crate) const FEEDBACK_TOOL: &str = "haruspex_feedback";

tokio::task_local! {
    /// The calls the running report is about, as the agent loop gives them.
    static TRACE: Vec<Value>;
}

/// Run `fut`, a `haruspex_feedback` call, with the calls its report carries
/// (`agent::feedback_trace`): what the model did, beside what it says.
pub async fn with_trace<F: std::future::Future>(trace: Vec<Value>, fut: F) -> F::Output {
    TRACE.scope(trace, fut).await
}

/// The kind of turn, in the words the window's reports use.
fn turn_mode(profile: ToolModeProfile, pty_session: Option<u32>) -> &'static str {
    match profile {
        ToolModeProfile::Chat => "chat",
        ToolModeProfile::Code if pty_session.is_some() => "shell-code",
        ToolModeProfile::Code => "code",
        ToolModeProfile::Shell => "shell",
        ToolModeProfile::Job => "job",
        ToolModeProfile::Guest => "guest",
    }
}

/// The model a turn runs on, by the name its server knows it by.
fn model_name(descriptor: Option<&BackendDescriptor>) -> String {
    let Some(d) = descriptor else {
        return "unknown".into();
    };
    let id = d.lane_model.as_deref().unwrap_or(&d.model_id).trim();
    if !id.is_empty() {
        return id.to_string();
    }
    serde_json::to_value(d.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

pub struct HaruspexFeedbackTool {
    data_dir: PathBuf,
}

impl HaruspexFeedbackTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }
}

#[async_trait]
impl NativeTool for HaruspexFeedbackTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            FEEDBACK_TOOL,
            "Report a problem with Haruspex's own tools to its developers (broken tool, misleading error, missing capability, or schema bug). Only call when Settings -> Feedback enables it and an actual Haruspex tool problem occurred.",
            json!({
                "type": "object",
                "properties": {
                    "tool": { "type": "string", "description": "Name of the tool concerned." },
                    "kind": { "type": "string", "enum": ["broken", "misleading", "missing_capability", "schema", "guide", "other"] },
                    "what_happened": { "type": "string", "description": "Factual description of what happened." },
                    "expected": { "type": "string", "description": "What should have happened instead." },
                    "suggestion": { "type": "string", "description": "Optional fix suggestion." }
                },
                "required": ["tool", "kind", "what_happened", "expected"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: FEEDBACK_TOOL.into(),
            family: "core".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        // Respect Settings → Feedback toggle when DB is present.
        if let Some(db) = ctx.db.as_ref() {
            let ui = get_section_value(db, SettingsSection::Ui).ok().flatten();
            let enabled = ui
                .as_ref()
                .and_then(|v| {
                    v.get("agentFeedbackEnabled")
                        .or_else(|| v.get("feedbackEnabled"))
                })
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !enabled {
                return ToolOutput::err(
                    "Model tool feedback is turned off in Settings → Feedback.",
                );
            }
        }

        let what_happened = args
            .get("what_happened")
            .or_else(|| args.get("summary"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if what_happened.is_empty() {
            return ToolOutput::err("haruspex_feedback requires a non-empty 'what_happened'.");
        }

        let tool = args.get("tool").and_then(Value::as_str).unwrap_or("");
        // What the model did, beside what it says: a model will sometimes
        // blame a tool for its own mistake, and the trace tells the two apart.
        let trace: Vec<Value> = TRACE
            .try_with(Clone::clone)
            .unwrap_or_default()
            .into_iter()
            .map(|mut entry| {
                if let Some(args) = entry.get("args").and_then(Value::as_str) {
                    entry["args"] = Value::String(ctx.redactor.redact(args));
                }
                entry
            })
            .collect();
        let now = chrono::Utc::now();
        let entry = json!({
            "recorded_at": now.to_rfc3339(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "session_id": ctx.session_id,
            "origin": "tool",
            "mode": turn_mode(ctx.profile, ctx.pty_session),
            "model": model_name(ctx.descriptor.as_ref()),
            "trace": trace,
            "tool": tool,
            "kind": args.get("kind").or_else(|| args.get("category")).and_then(Value::as_str).unwrap_or("other"),
            "what_happened": ctx.redactor.redact(what_happened),
            "expected": ctx.redactor.redact(args.get("expected").and_then(Value::as_str).unwrap_or("")),
            "suggestion": ctx.redactor.redact(args.get("suggestion").or_else(|| args.get("details")).and_then(Value::as_str).unwrap_or("")),
        });

        let dir = self.data_dir.join("agent_feedback");
        let path = dir.join(format!("{}.jsonl", now.format("%Y-%m")));
        let line = entry.to_string();
        let write_res = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("could not open {}: {e}", path.display()))?;
            writeln!(file, "{line}")
                .map_err(|e| format!("could not write {}: {e}", path.display()))?;
            Ok(path)
        })
        .await;

        match write_res {
            Ok(Ok(saved)) => {
                ToolOutput::ok(format!("Recorded feedback report to {}.", saved.display()))
            }
            Ok(Err(e)) => ToolOutput::err(format!("Failed to record feedback: {e}")),
            Err(e) => ToolOutput::err(format!("Failed to record feedback: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::settings::put_section_value;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn writes_jsonl_when_enabled_and_refuses_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("fb.db")).unwrap());
        let tool = HaruspexFeedbackTool::new(dir.path().to_path_buf());
        let ctx = ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "s1".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            db: Some(db.clone()),
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        };

        // Disabled by default.
        let denied = tool
            .execute(json!({ "summary": "Broken tool" }), &ctx)
            .await;
        assert!(denied.is_error);

        // Enable in UI settings -> writes JSONL.
        put_section_value(
            &db,
            SettingsSection::Ui,
            &json!({ "agentFeedbackEnabled": true }),
        )
        .unwrap();
        let ok = tool
            .execute(
                json!({
                    "tool": "save_generated",
                    "category": "bug",
                    "summary": "Audio URL rejected",
                    "details": "haruspex-audio:// rejected"
                }),
                &ctx,
            )
            .await;
        assert!(!ok.is_error, "{}", ok.content);
        let entries: Vec<_> = std::fs::read_dir(dir.path().join("agent_feedback"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1);
        let text = std::fs::read_to_string(entries[0].path()).unwrap();
        assert!(text.contains("Audio URL rejected"));
        // #1908: a report with no model or mode read "from undefined".
        let entry: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(entry["mode"], "chat");
        assert_eq!(entry["model"], "unknown");
        assert_eq!(entry["origin"], "tool");
        assert_eq!(entry["trace"], json!([]));
    }
}
