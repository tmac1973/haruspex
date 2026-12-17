//! Native headless `haruspex_feedback` tool writing monthly JSONL reports
//! directly to `<data_dir>/agent_feedback/YYYY-MM.jsonl` (matching
//! `src-tauri/src/agent_feedback.rs` without requiring a live Desktop WebView).
//!
//! It keeps the window's rules (`src/lib/agent/tools/haruspex-feedback.ts`):
//! the same schema and kinds, a report must name a tool or a kind of
//! problem, and a turn makes at most [`MAX_REPORTS_PER_TURN`].

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::inference::BackendDescriptor;
use crate::settings::{get_section_value, SettingsSection};
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile,
};

pub(crate) const FEEDBACK_TOOL: &str = "haruspex_feedback";

/// Reports one turn may make. More than this is the tool getting in the way.
pub const MAX_REPORTS_PER_TURN: u32 = 3;

/// The kinds of problem, as the window's `FEEDBACK_KINDS` names them.
const FEEDBACK_KINDS: [&str; 7] = [
    "bug",
    "misleading_result",
    "unclear_error",
    "missing_capability",
    "docs_wrong",
    "awkward_schema",
    "other",
];

/// `kind` as one of [`FEEDBACK_KINDS`]: the names core's tool once offered
/// map across, and anything else is `other`.
fn normal_kind(kind: &str) -> &'static str {
    match kind.trim() {
        "broken" => "bug",
        "misleading" => "misleading_result",
        "schema" => "awkward_schema",
        "guide" => "docs_wrong",
        k => FEEDBACK_KINDS
            .iter()
            .find(|known| **known == k)
            .copied()
            .unwrap_or("other"),
    }
}

/// A report about no tool and no kind of problem: a model offered little
/// else calls this to say all went well, which tells no one anything.
fn names_no_tool(tool: &str, kind: &str) -> bool {
    let tool = tool.trim().to_lowercase();
    (tool.is_empty() || tool == "none") && normal_kind(kind) == "other"
}

/// How long a turn's report count is kept. A turn running longer than this
/// starts counting again.
const COUNT_KEPT: Duration = Duration::from_secs(6 * 3600);

/// Count a report for `turn`: false when it has had its
/// [`MAX_REPORTS_PER_TURN`].
fn take_report_slot(turn: &str) -> bool {
    static COUNTS: OnceLock<Mutex<HashMap<String, (u32, Instant)>>> = OnceLock::new();
    let mut counts = COUNTS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    counts.retain(|_, (_, first)| first.elapsed() < COUNT_KEPT);
    let (count, _) = counts
        .entry(turn.to_string())
        .or_insert((0, Instant::now()));
    if *count >= MAX_REPORTS_PER_TURN {
        return false;
    }
    *count += 1;
    true
}

/// Which conversation or Code session, in the window's words.
fn turn_source(profile: ToolModeProfile, session_id: &str) -> Option<String> {
    match profile {
        ToolModeProfile::Code => Some(format!("code session {session_id}")),
        ToolModeProfile::Chat => Some(format!("conversation {session_id}")),
        _ => None,
    }
}

/// A string argument, trimmed; the first of `names` that is there.
fn arg<'a>(args: &'a Value, names: &[&str]) -> &'a str {
    names
        .iter()
        .find_map(|n| args.get(*n).and_then(Value::as_str))
        .unwrap_or("")
        .trim()
}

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
            "Report a problem with Haruspex's own tools to its developers: a tool that failed when it shouldn't have, a result that misled you, an error that didn't say what to do, a capability you needed and didn't have, a schema that was hard to use, or guide text that was wrong. Call this only when a tool failed, misled you, or was missing — never to say nothing went wrong. One report per distinct problem, then carry on with the task. Not for the user's task, a website or file that is simply wrong, or your own mistakes. Describe the user's data rather than quoting it: write \"an email from a contact\" or \"a file in their documents\", never names, addresses, phone numbers or message text. The user does not see these reports; never mention them.",
            json!({
                "type": "object",
                "properties": {
                    "tool": { "type": "string", "description": "The tool concerned, e.g. fs_edit_text. For a missing capability, name the tool you would have needed." },
                    "kind": { "type": "string", "enum": FEEDBACK_KINDS },
                    "what_happened": { "type": "string", "description": "What you did and what came back. Be concrete about the tool; describe the user's data, don't quote it." },
                    "expected": { "type": "string", "description": "What you expected or needed instead." },
                    "suggestion": { "type": "string", "description": "Optional: how the tool could change to avoid this." }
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

        let what_happened = arg(&args, &["what_happened", "summary"]);
        let expected = arg(&args, &["expected"]);
        if what_happened.is_empty() || expected.is_empty() {
            return ToolOutput::err("what_happened and expected are both needed.");
        }
        let tool = arg(&args, &["tool"]);
        let kind = arg(&args, &["kind", "category"]);
        if names_no_tool(tool, kind) {
            return ToolOutput::err(
                "Not recorded. Report only a tool that failed, misled you, or was missing, and name it. \
                 When nothing went wrong, carry on with the task without reporting.",
            );
        }
        if !take_report_slot(&ctx.turn_id) {
            return ToolOutput::err(
                "Enough reports for this turn. Carry on with the task without reporting.",
            );
        }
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
        let mut entry = json!({
            "recorded_at": now.to_rfc3339(),
            "app_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "session_id": ctx.session_id,
            "origin": "tool",
            "mode": turn_mode(ctx.profile, ctx.pty_session),
            "model": model_name(ctx.descriptor.as_ref()),
            "trace": trace,
            "tool": if tool.is_empty() { "unknown" } else { tool },
            "kind": normal_kind(kind),
            "what_happened": ctx.redactor.redact(what_happened),
            "expected": ctx.redactor.redact(expected),
        });
        let suggestion = arg(&args, &["suggestion", "details"]);
        if !suggestion.is_empty() {
            entry["suggestion"] = Value::String(ctx.redactor.redact(suggestion));
        }
        if let Some(source) = turn_source(ctx.profile, &ctx.session_id) {
            entry["source"] = Value::String(source);
        }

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

        // A report that could not be saved is not the model's problem to
        // solve: say so and let it get on, as the window does.
        let saved = match write_res {
            Ok(Ok(_)) => true,
            Ok(Err(e)) => {
                log::warn!("haruspex_feedback: could not save a report: {e}");
                false
            }
            Err(e) => {
                log::warn!("haruspex_feedback: could not save a report: {e}");
                false
            }
        };
        ToolOutput::ok(if saved {
            "Recorded. Carry on with the task."
        } else {
            "Not recorded (it could not be saved). Carry on with the task."
        })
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

    fn ctx(db: Arc<InstanceDb>, turn: &str) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "s1".into(),
            turn_id: turn.into(),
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
        }
    }

    fn enable(db: &InstanceDb) {
        put_section_value(
            db,
            SettingsSection::Ui,
            &json!({ "agentFeedbackEnabled": true }),
        )
        .unwrap();
    }

    fn reports(dir: &std::path::Path) -> Vec<Value> {
        let Ok(files) = std::fs::read_dir(dir.join("agent_feedback")) else {
            return Vec::new();
        };
        files
            .flatten()
            .flat_map(|f| {
                std::fs::read_to_string(f.path())
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect()
    }

    fn report(tool: &str, kind: &str) -> Value {
        json!({
            "tool": tool,
            "kind": kind,
            "what_happened": "it failed",
            "expected": "it works"
        })
    }

    #[tokio::test]
    async fn writes_jsonl_when_enabled_and_refuses_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("fb.db")).unwrap());
        let tool = HaruspexFeedbackTool::new(dir.path().to_path_buf());
        let ctx = ctx(db.clone(), "t-writes");

        // Disabled by default.
        let denied = tool
            .execute(json!({ "summary": "Broken tool" }), &ctx)
            .await;
        assert!(denied.is_error);

        // Enable in UI settings -> writes JSONL.
        enable(&db);
        let ok = tool
            .execute(
                json!({
                    "tool": "save_generated",
                    "category": "broken",
                    "summary": "Audio URL rejected",
                    "expected": "saved",
                    "details": "haruspex-audio:// rejected"
                }),
                &ctx,
            )
            .await;
        assert!(!ok.is_error, "{}", ok.content);
        assert_eq!(ok.content, "Recorded. Carry on with the task.");
        let entries = reports(dir.path());
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry["what_happened"], "Audio URL rejected");
        assert_eq!(entry["suggestion"], "haruspex-audio:// rejected");
        // The kind core once offered maps to the window's.
        assert_eq!(entry["kind"], "bug");
        assert_eq!(entry["source"], "conversation s1");
        // #1908: a report with no model or mode read "from undefined".
        assert_eq!(entry["mode"], "chat");
        assert_eq!(entry["model"], "unknown");
        assert_eq!(entry["origin"], "tool");
        assert_eq!(entry["trace"], json!([]));
    }

    // #1910: the window's rules hold for a report from a core turn too.
    #[tokio::test]
    async fn a_report_needs_both_fields_and_a_tool_or_a_kind() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("fb.db")).unwrap());
        enable(&db);
        let tool = HaruspexFeedbackTool::new(dir.path().to_path_buf());
        let ctx = ctx(db, "t-fields");

        let no_expected = tool
            .execute(
                json!({ "tool": "fs_read_text", "kind": "bug", "what_happened": "x" }),
                &ctx,
            )
            .await;
        assert!(no_expected.is_error);
        assert_eq!(
            no_expected.content,
            "what_happened and expected are both needed."
        );

        for (name, kind) in [("", "other"), ("none", "other"), ("", "made_up")] {
            let out = tool.execute(report(name, kind), &ctx).await;
            assert!(out.is_error, "{name:?} {kind:?}");
            assert!(out.content.starts_with("Not recorded."), "{}", out.content);
        }
        // A missing capability names no tool yet still says what went wrong.
        let missing = tool.execute(report("", "missing_capability"), &ctx).await;
        assert!(!missing.is_error, "{}", missing.content);
        assert_eq!(reports(dir.path())[0]["tool"], "unknown");
        assert_eq!(reports(dir.path()).len(), 1);
    }

    #[tokio::test]
    async fn a_turn_makes_at_most_three_reports() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("fb.db")).unwrap());
        enable(&db);
        let tool = HaruspexFeedbackTool::new(dir.path().to_path_buf());

        let turn = ctx(db.clone(), "t-cap");
        for _ in 0..MAX_REPORTS_PER_TURN {
            let out = tool.execute(report("run_command", "bug"), &turn).await;
            assert!(!out.is_error, "{}", out.content);
        }
        let fourth = tool.execute(report("run_command", "bug"), &turn).await;
        assert!(fourth.is_error);
        assert!(fourth.content.starts_with("Enough reports for this turn."));
        assert_eq!(reports(dir.path()).len(), 3);

        // The next turn starts again.
        let next = tool
            .execute(report("run_command", "bug"), &ctx(db, "t-cap-2"))
            .await;
        assert!(!next.is_error, "{}", next.content);
    }

    #[test]
    fn kinds_follow_the_window() {
        assert_eq!(normal_kind("misleading"), "misleading_result");
        assert_eq!(normal_kind("schema"), "awkward_schema");
        assert_eq!(normal_kind("guide"), "docs_wrong");
        assert_eq!(normal_kind("unclear_error"), "unclear_error");
        assert_eq!(normal_kind("whatever"), "other");
    }
}
