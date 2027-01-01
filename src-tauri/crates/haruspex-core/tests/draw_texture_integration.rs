//! `draw_texture` on whole turns: a Code session has it, and its line in the
//! prompt, while its Textures helper is on; the Shell has it with Full access
//! whatever that switch says. `make_asset` is offered by the same rules, by its
//! own helper, on a host that has it. `todo_write` has a helper of its own too,
//! in Code only, and a read-only session keeps it.

mod common;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use common::sse::{spawn_scripted_llm, sse_text, sse_tool};
use haruspex_core::code::{CodeSendTurnRequest, CodeTurnService};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::shell::{ShellSendTurnRequest, ShellTurnService};
use haruspex_core::tools::native::make_asset;
use haruspex_core::tools::{HostToolBridge, ToolDefinition, ToolExecContext, ToolMeta, ToolOutput};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

const LINE: &str = "- draw_texture — draw a tiling texture";
const ASSET_LINE: &str = "- make_asset — make a sprite";
const TODO_LINE: &str = "- todo_write — keep a list";

/// A host with an image model: it has `make_asset`.
struct Artist;

#[async_trait::async_trait]
impl HostToolBridge for Artist {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        vec![make_asset::definition()]
    }

    async fn execute(&self, _: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
        None
    }
}

/// Set up an image model in Settings and give the host its tool.
fn with_image_model(core: &HaruspexCore, db: &InstanceDb) {
    use haruspex_core::settings::{put_section_value, section_for_app_key};
    put_section_value(
        db,
        section_for_app_key("imageModels"),
        &json!({ "imageModels": [{ "id": "m", "name": "Ming", "backend": "local" }] }),
    )
    .unwrap();
    core.tools.set_host_bridge(Arc::new(Artist));
}

fn descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-texture".into(),
        calibration_key: Some("mock-texture".into()),
        context_size: 32_768,
        vision: false,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(4),
        model_reasoning: Default::default(),
        lane_model: None,
    }
}

fn args() -> Value {
    json!({
        "prompt": "grey gravel",
        "path": "tiles/gravel.png",
        "recipe": { "base": { "ramp": ["#202020", "#808080"] }, "layers": [] },
        "variants": 2
    })
}

enum Tab {
    /// The session's own helpers, and whether it is read-only.
    Code(Option<&'static str>, bool),
    /// With Full access or without.
    Shell(bool),
}

struct Ran {
    prompt: String,
    offered: bool,
    offered_asset: bool,
    offered_todo: bool,
    offered_skill_copy: bool,
    /// The names of the files in `tiles/` afterwards.
    drew: Vec<String>,
}

/// One turn whose model asks for a texture, with Settings' `textures` switch
/// as given (None: never set).
async fn run(tab: Tab, switch: Option<bool>) -> Ran {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("t1", "draw_texture", args()),
        _ => sse_text("Done."),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&data.path().join("t.db")).unwrap());
    if let Some(on) = switch {
        use haruspex_core::settings::{put_section_value, section_for_app_key};
        put_section_value(
            &db,
            section_for_app_key("codeHelpers"),
            &json!({ "codeHelpers": { "textures": on } }),
        )
        .unwrap();
    }
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        data.path().join("models"),
    )));
    with_image_model(&core, &db);
    let mut rx = core.events.subscribe();
    let folder = repo.path().to_string_lossy().into_owned();
    match tab {
        Tab::Code(helpers, read_only) => {
            let user = core.scopes.local().db.clone();
            let row = user.create_code_session(&folder, None, None).unwrap();
            if let Some(helpers) = helpers {
                let patch = serde_json::from_value(json!({ "helpers": helpers })).unwrap();
                user.update_code_session_meta(&row.id, &patch).unwrap();
            }
            let svc = CodeTurnService::new(core.clone());
            svc.set_test_descriptor(Some(descriptor(base_url)));
            svc.send_turn(
                CodeSendTurnRequest {
                    user_id: None,
                    session_id: row.id,
                    repo_root: folder,
                    content: "a gravel tile".into(),
                    thinking_enabled: Some(false),
                    reasoning_effort: None,
                    images: None,
                    history: None,
                    read_only,
                    custom_instructions: None,
                    max_iterations: None,
                    title: None,
                    checkpoint_at: None,
                    name_from: None,
                    spoken: None,
                    shown: None,
                },
                None,
                None,
            )
            .unwrap();
        }
        Tab::Shell(full_access) => {
            let svc = ShellTurnService::new(core.clone());
            svc.set_test_descriptor(Some(descriptor(base_url)));
            svc.send_turn(
                ShellSendTurnRequest {
                    user_id: None,
                    denied_tools: Default::default(),
                    command_reach: Default::default(),
                    session_id: "sh".into(),
                    content: "a gravel tile".into(),
                    cwd: folder,
                    os_name: "linux".into(),
                    shell_kind: "bash".into(),
                    full_access,
                    terminal_state: None,
                    history: None,
                    images: None,
                    thinking_enabled: Some(false),
                    project_instructions: None,
                    spoken: None,
                },
                None,
            )
            .unwrap();
        }
    }
    let ended = async {
        loop {
            while let Some(ev) = rx.try_recv() {
                if matches!(ev.event, CoreEvent::TurnComplete { .. }) {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), ended)
        .await
        .expect("the turn ends");

    let first = recorded.lock().unwrap()[0].clone();
    let offers = |name: &str| {
        first["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|t| t["function"]["name"] == name))
    };
    let mut drew: Vec<String> = std::fs::read_dir(repo.path().join("tiles"))
        .map(|dir| {
            dir.map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    drew.sort();
    Ran {
        prompt: first["messages"][0]["content"].as_str().unwrap().into(),
        offered: offers("draw_texture"),
        offered_asset: offers("make_asset"),
        offered_todo: offers("todo_write"),
        offered_skill_copy: offers("copy_skill_files"),
        drew,
    }
}

#[tokio::test]
async fn a_code_session_draws_textures_unless_it_or_settings_switched_them_off() {
    let cases = [
        (None, None, true),
        (None, Some(false), false),
        // The session's own choice beats Settings, either way.
        (Some(r#"["preview","textures"]"#), Some(false), true),
        (Some(r#"["preview","-textures"]"#), None, false),
        // A list from before the helper existed follows Settings.
        (Some(r#"["preview"]"#), None, true),
        (Some(r#"["preview"]"#), Some(false), false),
    ];
    for (helpers, switch, on) in cases {
        let ran = run(Tab::Code(helpers, false), switch).await;
        let what = format!("{helpers:?}, Settings {switch:?}");
        assert_eq!(ran.offered, on, "{what}");
        assert_eq!(ran.prompt.contains(LINE), on, "{what}");
        let want: &[&str] = if on {
            &["gravel.png", "gravel_1.png"]
        } else {
            &[]
        };
        assert_eq!(ran.drew, want, "{what}");
    }
}

#[tokio::test]
async fn a_read_only_session_is_not_offered_it() {
    let ran = run(Tab::Code(None, true), None).await;
    assert!(!ran.offered && !ran.prompt.contains(LINE) && ran.drew.is_empty());
    assert!(!ran.offered_asset && !ran.prompt.contains(ASSET_LINE));
    assert!(!ran.offered_skill_copy);
    assert!(run(Tab::Code(None, false), None).await.offered_skill_copy);
    // The to-do list writes no file.
    assert!(ran.offered_todo && ran.prompt.contains(TODO_LINE));
}

#[tokio::test]
async fn the_shell_has_it_with_full_access_whatever_codes_switch_says() {
    let full = run(Tab::Shell(true), Some(false)).await;
    assert!(full.offered && full.offered_asset && !full.offered_todo);
    assert!(full.offered_skill_copy);
    assert_eq!(full.drew, ["gravel.png", "gravel_1.png"]);
    let read_only = run(Tab::Shell(false), None).await;
    assert!(!read_only.offered && !read_only.offered_asset && read_only.drew.is_empty());
    assert!(!read_only.offered_skill_copy);
}

#[tokio::test]
async fn a_code_session_makes_sprites_unless_it_switched_them_off() {
    let cases = [
        (None, true),
        (Some(r#"["-textures","-assets"]"#), false),
        (Some(r#"["-textures","assets"]"#), true),
        // A list from before the helper existed follows Settings.
        (Some(r#"["preview"]"#), true),
    ];
    for (helpers, on) in cases {
        let ran = run(Tab::Code(helpers, false), None).await;
        assert_eq!(ran.offered_asset, on, "{helpers:?}");
        assert_eq!(ran.prompt.contains(ASSET_LINE), on, "{helpers:?}");
    }
}

#[tokio::test]
async fn a_code_session_keeps_a_to_do_list_unless_it_switched_it_off() {
    let cases = [
        (None, true),
        (Some(r#"["-todos"]"#), false),
        (Some(r#"["todos"]"#), true),
        // A list from before the helper existed follows Settings.
        (Some(r#"["preview"]"#), true),
    ];
    for (helpers, on) in cases {
        let ran = run(Tab::Code(helpers, false), None).await;
        assert_eq!(ran.offered_todo, on, "{helpers:?}");
        assert_eq!(ran.prompt.contains(TODO_LINE), on, "{helpers:?}");
    }
}
