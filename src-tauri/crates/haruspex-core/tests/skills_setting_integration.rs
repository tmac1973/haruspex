//! Settings → Skills → When the model uses skills, in the turns core runs:
//! what the model is told and offered in Chat, Shell and Code, and in the
//! turns a job or a subtask runs.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::agent::AgentTurnConfig;
use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnService};
use haruspex_core::code::subtasks::run_read_subtask;
use haruspex_core::code::{CodeSendTurnRequest, CodeTurnService};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::settings::{put_section_value, section_for_app_key};
use haruspex_core::shell::{ShellSendTurnRequest, ShellTurnService};
use haruspex_core::tools::{HeadlessInteractionDelegate, ToolModeProfile};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm, sse_text, sse_tool};

use ModelCapabilityTier::{Medium, SmallLean};

/// A skill run with `/name`, as the input box sends it.
const SLASH_MESSAGE: &str = "<skill_content name=\"deploy-check\">\nRead references/steps.md first.\n</skill_content>\n\nThe user ran the \"deploy-check\" skill. Follow them for this message:\n\ncheck it";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Chat,
    Shell,
    Code,
}

const TABS: [Tab; 3] = [Tab::Chat, Tab::Shell, Tab::Code];

fn descriptor(base_url: String, tier: ModelCapabilityTier) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: tier,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-skills".into(),
        calibration_key: Some("mock-skills".into()),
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

/// A core whose user has the skill `deploy-check`, with a file of its own, and
/// `tidy-folder`, which covers `fs_list_dir`, and `setting` for when the model uses skills (`None`: never saved).
fn core_with_a_skill(setting: Option<&str>) -> (tempfile::TempDir, Arc<HaruspexCore>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("skills.db")).unwrap());
    if let Some(setting) = setting {
        put_section_value(
            &db,
            section_for_app_key("skills"),
            &json!({ "skills": { "autonomous": setting } }),
        )
        .unwrap();
    }
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let skill = core.scopes.local().paths.skills().join("deploy-check");
    std::fs::create_dir_all(skill.join("references")).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: deploy-check\ndescription: Checks a deploy.\n---\n\nRead references/steps.md first.\n",
    )
    .unwrap();
    std::fs::write(skill.join("references/steps.md"), "Ping the server.").unwrap();
    let covering = core.scopes.local().paths.skills().join("tidy-folder");
    std::fs::create_dir_all(&covering).unwrap();
    std::fs::write(
        covering.join("SKILL.md"),
        "---\nname: tidy-folder\ndescription: Tidies.\nmetadata:\n  haruspex-tools: fs_list_dir\n---\n\nList first.\n",
    )
    .unwrap();
    (dir, core)
}

/// Every model request of one turn in `tab`, whose user says `content` and
/// whose model makes `calls`, one a reply, then answers.
async fn turn_requests(
    tab: Tab,
    setting: Option<&str>,
    tier: ModelCapabilityTier,
    content: &str,
    calls: Vec<(&'static str, Value)>,
) -> Vec<Value> {
    let (base_url, recorded) = spawn_scripted_llm(move |idx, _| match calls.get(idx) {
        Some((name, args)) => sse_tool(&format!("call-{idx}"), name, args.clone()),
        None => sse_text("Done."),
    })
    .await;
    let (dir, core) = core_with_a_skill(setting);
    let descriptor = Some(descriptor(base_url, tier));
    let folder = dir.path().to_string_lossy().into_owned();
    let mut rx = core.events.subscribe();
    match tab {
        Tab::Chat => {
            let svc = ChatTurnService::new(core.clone());
            svc.set_test_descriptor(descriptor);
            let req = ChatSendTurnRequest {
                user_id: None,
                denied_tools: Default::default(),
                command_reach: Default::default(),
                conversation_id: "skills-chat".into(),
                content: content.into(),
                workdir: Some(folder),
                thinking_enabled: Some(false),
                reasoning_effort: None,
                custom_instructions: None,
                images: None,
                max_iterations: None,
                deep_research: None,
                spoken: None,
            };
            svc.send_turn(req, None, None).unwrap();
        }
        Tab::Shell => {
            let svc = ShellTurnService::new(core.clone());
            svc.set_test_descriptor(descriptor);
            let req = ShellSendTurnRequest {
                user_id: None,
                denied_tools: Default::default(),
                command_reach: Default::default(),
                session_id: "skills-shell".into(),
                content: content.into(),
                cwd: folder,
                os_name: "linux".into(),
                shell_kind: "bash".into(),
                full_access: true,
                terminal_state: None,
                history: None,
                images: None,
                thinking_enabled: Some(false),
                project_instructions: None,
                spoken: None,
            };
            svc.send_turn(req, None).unwrap();
        }
        Tab::Code => {
            let svc = CodeTurnService::new(core.clone());
            svc.set_test_descriptor(descriptor);
            let req = CodeSendTurnRequest {
                user_id: None,
                session_id: "skills-code".into(),
                repo_root: folder,
                content: content.into(),
                thinking_enabled: Some(false),
                reasoning_effort: None,
                images: None,
                history: None,
                read_only: false,
                custom_instructions: None,
                max_iterations: None,
                title: None,
                checkpoint_at: None,
                name_from: None,
                spoken: None,
                shown: None,
            };
            svc.send_turn(req, None, None).unwrap();
        }
    }
    for _ in 0..250 {
        let over = std::iter::from_fn(|| rx.try_recv())
            .any(|ev| matches!(ev.event, CoreEvent::TurnComplete { .. }));
        if over {
            return taken(&recorded);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the {tab:?} turn never completed");
}

fn taken(recorded: &Arc<Mutex<Vec<Value>>>) -> Vec<Value> {
    recorded.lock().unwrap().clone()
}

fn offered(request: &Value) -> Vec<&str> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str())
                .collect()
        })
        .unwrap_or_default()
}

fn system(request: &Value) -> &str {
    request["messages"][0]["content"].as_str().unwrap()
}

/// The results of the tool calls in `request`'s messages, in order.
fn tool_results(request: &Value) -> Vec<&str> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str())
        .collect()
}

#[tokio::test]
async fn the_model_sees_and_loads_skills_only_when_the_setting_lets_it() {
    // (the setting, the model's tier, whether the model may pick a skill)
    let cases = [
        (None, Medium, true),
        (None, SmallLean, false),
        (Some("auto"), Medium, true),
        (Some("auto"), SmallLean, false),
        (Some("on"), Medium, true),
        (Some("on"), SmallLean, true),
        (Some("off"), Medium, false),
        (Some("off"), SmallLean, false),
    ];
    for tab in TABS {
        for (setting, tier, may) in cases {
            let requests = turn_requests(tab, setting, tier, "check the deploy", vec![]).await;
            let case = format!("{tab:?}, {setting:?}, {tier:?}");
            assert_eq!(
                system(&requests[0]).contains("deploy-check"),
                may,
                "listed: {case}"
            );
            assert_eq!(
                offered(&requests[0]).contains(&"load_skill"),
                may,
                "offered: {case}"
            );
        }
    }
}

/// Saving one is the user's own request, so the setting doesn't come into it.
#[tokio::test]
async fn every_tab_can_save_a_skill_whatever_the_setting() {
    for tab in TABS {
        for setting in ["on", "off"] {
            let requests = turn_requests(tab, Some(setting), Medium, "save it", vec![]).await;
            for tool in ["create_skill", "update_skill"] {
                let offered = offered(&requests[0]);
                assert!(offered.contains(&tool), "{tool}, {tab:?}, {setting}");
            }
        }
    }
}

#[tokio::test]
async fn a_skill_run_by_name_reads_its_files_when_the_model_may_not_pick_one() {
    let calls = || {
        vec![
            ("load_skill", json!({ "name": "deploy-check" })),
            (
                "read_skill_file",
                json!({ "skill": "deploy-check", "path": "references/steps.md" }),
            ),
        ]
    };
    for tab in TABS {
        for (setting, tier) in [
            (Some("off"), Medium),
            (Some("off"), SmallLean),
            (Some("auto"), SmallLean),
        ] {
            let requests = turn_requests(tab, setting, tier, SLASH_MESSAGE, calls()).await;
            let case = format!("{tab:?}, {setting:?}, {tier:?}");
            assert!(
                offered(&requests[0]).contains(&"read_skill_file"),
                "not offered: {case}"
            );
            let last = requests.last().unwrap();
            // The skill's instructions are in the message, not in the prompt.
            assert!(!system(last).contains("deploy-check"), "listed: {case}");
            assert!(last["messages"].to_string().contains("skill_content"));
            let results = tool_results(last);
            assert!(results[0].contains("not permitted"), "{case}: {results:?}");
            assert_eq!(results[1], "Ping the server.", "{case}");
        }
    }
}

/// On a small model most of the skill tools wait behind `load_tools`, which
/// gives a family whole.
#[tokio::test]
async fn load_tools_does_not_give_load_skill_while_the_setting_is_off() {
    for tab in [Tab::Chat, Tab::Code] {
        for (setting, may) in [("off", false), ("auto", false), ("on", true)] {
            let load = vec![("load_tools", json!({ "families": ["skills"] }))];
            let requests = turn_requests(tab, Some(setting), SmallLean, "hi", load).await;
            let results = tool_results(requests.last().unwrap());
            assert!(results[0].contains("\"create_skill\""), "{}", results[0]);
            assert_eq!(
                results[0].contains("\"load_skill\""),
                may,
                "{tab:?}, {setting}"
            );
        }
    }
}

#[tokio::test]
async fn the_first_call_of_a_covered_tool_loads_its_skill_and_the_next_one_runs() {
    let list = || ("fs_list_dir", json!({ "path": "." }));
    for tab in TABS {
        let calls = vec![list(), list()];
        let requests = turn_requests(tab, Some("on"), Medium, "tidy up", calls.clone()).await;
        let results = tool_results(requests.last().unwrap());
        assert!(
            results[0].starts_with("<skill_content name=\"tidy-folder\">\nList first."),
            "{tab:?}: {}",
            results[0]
        );
        assert!(results[0].contains("This fs_list_dir call was not run."));
        // The same call again is what it asked for, not a repeat.
        assert!(results[1].contains("models") || results[1].contains("skills.db"));
        assert!(!results[1].contains("Haruspex hint"), "{}", results[1]);

        // Nor does `use_tool` get round it, in the tabs that have it.
        if tab != Tab::Shell {
            let proxied = json!({ "name": "fs_list_dir", "arguments": { "path": "." } });
            let calls = vec![("use_tool", proxied)];
            let requests = turn_requests(tab, Some("on"), Medium, "tidy up", calls).await;
            let results = tool_results(requests.last().unwrap());
            assert!(results[0].contains("List first."), "{tab:?}: {results:?}");
        }

        // A model that may not pick a skill isn't given one.
        let requests = turn_requests(tab, Some("off"), Medium, "tidy up", calls).await;
        let results = tool_results(requests.last().unwrap());
        assert!(!results[0].contains("skill_content"), "{tab:?}");
    }
}

#[tokio::test]
async fn a_skills_files_can_be_read_only_once_it_is_loaded() {
    let file = || {
        (
            "read_skill_file",
            json!({ "skill": "deploy-check", "path": "references/steps.md" }),
        )
    };
    let calls = vec![
        file(),
        ("load_skill", json!({ "name": "deploy-check" })),
        file(),
    ];
    for tab in TABS {
        let requests = turn_requests(tab, None, Medium, "check", calls.clone()).await;
        let results = tool_results(requests.last().unwrap());
        assert!(
            results[0].contains("Load it with load_skill first"),
            "{tab:?}"
        );
        assert!(results[1].contains("<file>references/steps.md</file>"));
        assert_eq!(results[2], "Ping the server.", "{tab:?}");
    }
}

#[tokio::test]
async fn a_subtask_and_a_job_have_no_skills_whatever_the_setting() {
    for setting in ["auto", "on"] {
        let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("A full report.")).await;
        let (dir, core) = core_with_a_skill(Some(setting));
        let descriptor = descriptor(base_url, Medium);
        run_read_subtask(
            &core,
            "skills-code",
            descriptor.clone(),
            dir.path().to_path_buf(),
            "find the callers",
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let subtask = taken(&recorded);

        // What a research job's turn runs with: all its profile offers.
        let mut cfg = AgentTurnConfig::new("job-1-run-1", "job-1-run-1-research", descriptor);
        cfg.profile = ToolModeProfile::Job;
        core.run_ephemeral(
            cfg,
            "Research this.",
            "the deploy",
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let job = taken(&recorded).split_off(subtask.len());

        for (who, request) in [("subtask", &subtask[0]), ("job", &job[0])] {
            assert!(!system(request).contains("deploy-check"), "{who}");
            for tool in ["load_skill", "read_skill_file"] {
                assert!(!offered(request).contains(&tool), "{who}, {setting}");
            }
        }
    }
}
