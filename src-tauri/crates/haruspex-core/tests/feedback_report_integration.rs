//! A `haruspex_feedback` report filed in a core turn (a Code session, the
//! server) carries the model, the kind of turn and the calls before it, as
//! the window's reports do. Without them a report read "from undefined", and
//! no one could tell a broken tool from the model's own mistake (#1908).

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::agent::{AgentTurnConfig, ChatMessage};
use haruspex_core::db::InstanceDb;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::tools::native::feedback::HaruspexFeedbackTool;
use haruspex_core::tools::{
    HeadlessInteractionDelegate, NativeTool, ToolDefinition, ToolExecContext, ToolMeta,
    ToolModeProfile, ToolOutput, ToolRegistry,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm, sse_stream, sse_text, tool_calls_delta, usage};

/// A tool that fails, for the model to report on.
struct Render;

#[async_trait]
impl NativeTool for Render {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function("render", "Render the frames.", json!({ "type": "object" }))
    }
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "render".into(),
            family: "core".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }
    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        ToolOutput::err("Error: the frames folder is missing")
    }
}

fn descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-model".into(),
        calibration_key: Some("mock".into()),
        context_size: 8192,
        vision: false,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(2),
        model_reasoning: Default::default(),
        lane_model: None,
    }
}

#[tokio::test]
async fn a_report_carries_the_model_the_mode_and_the_calls_before_it() {
    let (base_url, _recorded) = spawn_scripted_llm(|turn, _| match turn {
        0 => sse_stream(
            &[tool_calls_delta(&[(
                "call-render",
                "render",
                json!({ "frames": 48 }),
            )])],
            "tool_calls",
            Some(usage(20, 10)),
        ),
        1 => sse_stream(
            &[tool_calls_delta(&[(
                "call-report",
                "haruspex_feedback",
                json!({
                    "tool": "render",
                    "kind": "broken",
                    "what_happened": "render said the folder is missing",
                    "expected": "the frames"
                }),
            )])],
            "tool_calls",
            Some(usage(30, 10)),
        ),
        _ => sse_text("Reported."),
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("test.db")).unwrap());
    put_section_value(
        &db,
        SettingsSection::Ui,
        &json!({ "agentFeedbackEnabled": true }),
    )
    .unwrap();
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(Render));
    registry.register_native(Arc::new(HaruspexFeedbackTool::new(
        dir.path().to_path_buf(),
    )));
    let mut cfg = HaruspexCoreConfig::headless(db, dir.path().join("models"));
    cfg.tools = Some(registry);
    let core = HaruspexCore::new(cfg);

    let mut turn = AgentTurnConfig::new("s", "t", descriptor(base_url));
    turn.profile = ToolModeProfile::Code;
    let result = core
        .run_agent_turn(
            turn,
            vec![ChatMessage::user("render the frames")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result.final_answer, "Reported.");

    let reports = dir.path().join("agent_feedback");
    let file = std::fs::read_dir(&reports)
        .unwrap()
        .flatten()
        .next()
        .unwrap();
    let text = std::fs::read_to_string(file.path()).unwrap();
    let report: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(report["model"], "mock-model");
    assert_eq!(report["mode"], "code");
    assert_eq!(report["origin"], "tool");
    let trace = report["trace"].as_array().unwrap();
    assert_eq!(trace.len(), 1, "{trace:?}");
    assert_eq!(trace[0]["tool"], "render");
    assert_eq!(trace[0]["error"], true);
    assert_eq!(trace[0]["args"], r#"{"frames":48}"#);
    assert!(trace[0]["result"]
        .as_str()
        .unwrap()
        .starts_with("Error: the frames folder is missing"));
}
