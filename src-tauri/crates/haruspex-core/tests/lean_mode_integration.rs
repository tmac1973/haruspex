//! Settings → General → Lean mode, in the Chat turns core runs: the turn has
//! the lean tools and no way to more, and is told so.

mod common;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnService};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::settings::{put_section_value, section_for_app_key, SettingsSection};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm, sse_text, sse_tool};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lean {
    Off,
    On,
    PlusFiles,
}

/// One Chat turn and what it left behind.
struct Turn {
    dir: tempfile::TempDir,
    /// The bodies the model was sent.
    requests: Vec<Value>,
}

impl Turn {
    fn tools(&self) -> Vec<&str> {
        let tools = self.requests[0]["tools"].as_array().unwrap();
        let mut names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        names.sort_unstable();
        names
    }

    fn system(&self) -> &str {
        self.requests[0]["messages"][0]["content"].as_str().unwrap()
    }

    /// The results of the turn's calls, in order.
    fn results(&self) -> Vec<&str> {
        let last = self.requests.last().unwrap()["messages"]
            .as_array()
            .unwrap();
        last.iter()
            .filter(|m| m["role"] == "tool")
            .filter_map(|m| m["content"].as_str())
            .collect()
    }
}

struct Ask {
    lean: Lean,
    /// The model picks skills by itself (Settings → Skills → Always).
    picks_skills: bool,
    with_folder: bool,
    vision: bool,
    /// The tools of a guest's turn.
    guest: Option<Vec<String>>,
}

impl Ask {
    fn with(lean: Lean) -> Self {
        Self {
            lean,
            picks_skills: false,
            with_folder: true,
            vision: true,
            guest: None,
        }
    }
}

/// Run a turn whose model makes `calls`, one a reply, then answers. The user
/// has the skills `notes` and `song`, which covers a tool lean mode lacks.
async fn run(ask: Ask, calls: Vec<(&'static str, Value)>) -> Turn {
    let (base_url, recorded) = spawn_scripted_llm(move |idx, _| match calls.get(idx) {
        Some((name, args)) => sse_tool(&format!("call-{idx}"), name, args.clone()),
        None => sse_text("Done."),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("lean.db")).unwrap());
    let ui = json!({
        "leanMode": ask.lean != Lean::Off,
        "leanFileWrites": ask.lean == Lean::PlusFiles,
    });
    put_section_value(&db, SettingsSection::Ui, &ui).unwrap();
    if ask.picks_skills {
        let skills = json!({ "skills": { "autonomous": "on" } });
        put_section_value(&db, section_for_app_key("skills"), &skills).unwrap();
    }
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    for (name, tools) in [("notes", "web_search"), ("song", "generate_music")] {
        let skill = core.scopes.local().paths.skills().join(name);
        std::fs::create_dir_all(&skill).unwrap();
        let text = format!(
            "---\nname: {name}\ndescription: d\nmetadata:\n  haruspex-tools: {tools}\n---\n\nSteps.\n"
        );
        std::fs::write(skill.join("SKILL.md"), text).unwrap();
    }
    let folder = dir.path().join("work");
    std::fs::create_dir(&folder).unwrap();

    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(BackendDescriptor {
        kind: BackendKind::Remote,
        // As the descriptor is resolved with lean mode on.
        capability_tier: match ask.lean {
            Lean::Off => ModelCapabilityTier::Medium,
            _ => ModelCapabilityTier::SmallLean,
        },
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-lean".into(),
        calibration_key: Some("mock-lean".into()),
        context_size: 32_768,
        vision: ask.vision,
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
    }));
    let req = ChatSendTurnRequest {
        user_id: None,
        denied_tools: Default::default(),
        command_reach: Default::default(),
        conversation_id: "lean-chat".into(),
        content: "hello".into(),
        workdir: ask
            .with_folder
            .then(|| folder.to_string_lossy().into_owned()),
        thinking_enabled: Some(false),
        reasoning_effort: None,
        custom_instructions: None,
        images: None,
        max_iterations: None,
        deep_research: None,
        spoken: None,
    };
    let mut rx = core.events.subscribe();
    svc.send_turn_with_allowlist(req, None, None, ask.guest)
        .unwrap();
    for _ in 0..250 {
        let over = std::iter::from_fn(|| rx.try_recv())
            .any(|ev| matches!(ev.event, CoreEvent::TurnComplete { .. }));
        if over {
            let requests = recorded.lock().unwrap().clone();
            return Turn { dir, requests };
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the turn never completed");
}

#[tokio::test]
async fn a_lean_chat_has_the_lean_tools_and_nothing_to_load_more_with() {
    let full = run(Ask::with(Lean::Off), vec![]).await;
    for tool in ["fs_write_text", "create_skill", "notebook_create"] {
        assert!(full.tools().contains(&tool), "{tool}: {:?}", full.tools());
    }
    assert!(!full.system().contains("LEAN MODE"));

    let lean = run(Ask::with(Lean::On), vec![]).await;
    // The readers of PDF, Word and sheets are the host's, which this core
    // hasn't got.
    let reads = [
        "fetch_url",
        "fs_list_dir",
        "fs_read_image",
        "fs_read_text",
        "haruspex_docs",
        "image_search",
        "research_url",
        "web_search",
    ];
    assert_eq!(lean.tools(), reads);
    assert!(lean.system().contains("LEAN MODE"));
    assert!(!lean.system().contains("load_tools"));

    let files = run(Ask::with(Lean::PlusFiles), vec![]).await;
    assert!(files.tools().contains(&"fs_write_text"));
    assert!(!files.tools().contains(&"fs_edit_text"));
    assert!(files.system().contains("call fs_write_document"));
}

#[tokio::test]
async fn a_lean_chat_sends_no_schema_the_model_cannot_use() {
    let blind = Ask {
        vision: false,
        ..Ask::with(Lean::On)
    };
    let tools = run(blind, vec![]).await;
    assert!(tools.tools().contains(&"fs_read_text"));
    assert!(!tools.tools().contains(&"fs_read_image"));

    let no_folder = Ask {
        with_folder: false,
        ..Ask::with(Lean::PlusFiles)
    };
    let turn = run(no_folder, vec![]).await;
    assert!(!turn.tools().iter().any(|tool| tool.starts_with("fs_")));
    assert!(!turn.system().contains("working folder"));
}

#[tokio::test]
async fn a_lean_chat_refuses_what_it_was_not_given() {
    let write = || ("fs_write_text", json!({ "path": "a.md", "content": "Hi" }));
    let calls = vec![
        ("load_tools", json!({ "families": ["documents", "skills"] })),
        (
            "create_skill",
            json!({ "name": "x", "description": "d", "body": "b" }),
        ),
        write(),
    ];
    let lean = run(Ask::with(Lean::On), calls).await;
    assert_eq!(lean.results().len(), 3);
    for result in lean.results() {
        assert!(result.contains("not permitted"), "{result}");
    }
    assert!(!lean.dir.path().join("work/a.md").exists());

    let files = run(Ask::with(Lean::PlusFiles), vec![write()]).await;
    let saved = std::fs::read_to_string(files.dir.path().join("work/a.md"));
    assert_eq!(saved.unwrap(), "Hi", "{:?}", files.results());
}

#[tokio::test]
async fn a_lean_chat_is_told_only_the_skills_it_can_run() {
    let picks = |lean| Ask {
        picks_skills: true,
        ..Ask::with(lean)
    };
    let load = || {
        vec![
            ("load_skill", json!({ "name": "notes" })),
            ("load_skill", json!({ "name": "song" })),
        ]
    };
    let lean = run(picks(Lean::On), load()).await;
    assert!(lean.system().contains("`notes`") && !lean.system().contains("`song`"));
    assert!(lean.results()[0].starts_with("<skill_content name=\"notes\">"));
    assert!(lean.results()[1].contains("no skill \"song\""));

    let full = run(picks(Lean::Off), vec![]).await;
    assert!(full.system().contains("`song`"));
}

#[tokio::test]
async fn a_guests_turn_keeps_its_own_list_in_lean_mode() {
    let guest = Ask {
        guest: Some(vec!["web_search".into(), "ask_user_question".into()]),
        ..Ask::with(Lean::On)
    };
    let turn = run(guest, vec![]).await;
    assert_eq!(turn.tools(), ["ask_user_question", "web_search"]);
    assert!(!turn.system().contains("LEAN MODE"));
}
