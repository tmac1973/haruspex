//! Deferred tool loading (`load_tools`, `use_tool`, `recall_result`): a
//! turn that defers sends its core tools and lists the rest by family, which
//! the model loads when a request needs them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::agent::context_budget::RECALL_TOOL;
use crate::agent::types::AgentTurnConfig;
use crate::tools::mcp::families::{connected_families, families_of, family_of};
use crate::tools::mcp::MCP_TOOL_PREFIX;
use crate::tools::registry::profile_allows_mcp;
use crate::tools::{ExternalToolDelegate, ToolDefinition, ToolRegistry};

/// Auto defers for models above this many billion parameters (and for one
/// whose name gives no size); smaller ones pick the right family less often.
const AUTO_MIN_PARAMS_B: f64 = 12.0;

/// Whether a Chat or Code turn defers its tool families: Settings → General
/// → Load tools when needed (`deferTools`). Lean mode always does: its short
/// tool list is the deferred one. Off sends every tool; On defers whatever
/// the model; Auto defers for models above 12B and for one whose size its
/// name doesn't give.
pub fn turn_defers_tools(
    db: &crate::db::InstanceDb,
    descriptor: &crate::inference::BackendDescriptor,
) -> bool {
    if lean_mode(db) {
        return true;
    }
    let ui = crate::settings::get_section_value(db, crate::settings::SettingsSection::Ui)
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    match ui.get("deferTools").and_then(Value::as_str) {
        Some("off") => false,
        Some("on") => true,
        _ => crate::inference::parse_params_b(&descriptor.model_id)
            .is_none_or(|b| b > AUTO_MIN_PARAMS_B),
    }
}

/// Settings → General → Lean mode.
pub fn lean_mode(db: &crate::db::InstanceDb) -> bool {
    crate::settings::get_section_value(db, crate::settings::SettingsSection::Ui)
        .ok()
        .flatten()
        .and_then(|ui| ui.get("leanMode").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// The families a turn on `tier` holds back when it defers (`defer`): what
/// its prompt lists for `load_tools`, each with the tools it holds back in
/// brackets (`documents (fs_write_slides, fs_write_spreadsheet)`). Without
/// them a model that already has `fs_write_document` takes "documents" to be
/// that one tool, and writes a deck by hand. A family a setting has switched
/// off (screen capture, video editing) isn't offered at all, so it isn't
/// listed.
pub fn held_back_families(
    db: &crate::db::InstanceDb,
    user: Option<&crate::db::UserDb>,
    registry: &ToolRegistry,
    tier: crate::inference::ModelCapabilityTier,
    defer: Option<bool>,
) -> Vec<String> {
    let off = crate::tools::settings_gates::families_switched_off(db, user);
    let policy = crate::tools::ToolPolicy {
        tier,
        defer,
        ..Default::default()
    };
    registry
        .deferred_families()
        .into_iter()
        .filter(|family| policy.holds_back(family) && !off.contains(&family.as_str()))
        .map(|family| {
            let tools = registry.deferred_tool_names(&family);
            if tools.is_empty() {
                family
            } else {
                format!("{family} ({})", tools.join(", "))
            }
        })
        .collect()
}

/// The MCP tools the turn may use, by family: what `load_tools` gives for an
/// MCP family. A tool the window hosts comes with the window's schema.
pub fn mcp_family_definitions(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    external: Option<&Arc<dyn ExternalToolDelegate>>,
) -> BTreeMap<String, Vec<ToolDefinition>> {
    let mut out: BTreeMap<String, Vec<ToolDefinition>> = BTreeMap::new();
    if config.tool_allowlist.is_some() || !profile_allows_mcp(config.profile) {
        return out;
    }
    let Some(bridge) = registry.mcp_bridge() else {
        return out;
    };
    let families = connected_families(bridge.as_ref());
    let hosted: HashMap<String, ToolDefinition> = external
        .map(|ext| ext.hosted_definitions())
        .unwrap_or_default()
        .into_iter()
        .filter(|d| {
            d.function.name.starts_with(MCP_TOOL_PREFIX) && !registry.runs_in_core(&d.function.name)
        })
        .map(|d| (d.function.name.clone(), d))
        .collect();
    for def in bridge.list_tools_sync() {
        let name = def.function.name.clone();
        if !config.is_tool_permitted(&name) {
            continue;
        }
        if let Some(family) = family_of(&families, &name) {
            let def = hosted.get(&name).cloned().unwrap_or(def);
            out.entry(family).or_default().push(def);
        }
    }
    out
}

/// The MCP families a deferring turn that may use `mcp_tools` lists for
/// `load_tools`: one for each connected server it has a tool of.
pub fn held_back_mcp_families(registry: &ToolRegistry, mcp_tools: &HashSet<String>) -> Vec<String> {
    let Some(bridge) = registry.mcp_bridge() else {
        return Vec::new();
    };
    families_of(&connected_families(bridge.as_ref()), mcp_tools)
}

pub const LOAD_TOOLS_NAME: &str = "load_tools";
pub const USE_TOOL_NAME: &str = "use_tool";

pub fn load_tools_definition() -> ToolDefinition {
    ToolDefinition::function(
        LOAD_TOOLS_NAME,
        "Load schemas for one or more deferred tool families so you can call them via use_tool.",
        json!({
            "type": "object",
            "properties": {
                "families": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Deferred tool family names to load"
                }
            },
            "required": ["families"]
        }),
    )
}

pub fn use_tool_definition() -> ToolDefinition {
    ToolDefinition::function(
        USE_TOOL_NAME,
        "Invoke a deferred tool whose family was loaded via load_tools.",
        json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "Target tool name" },
                "arguments": { "type": "object", "description": "JSON arguments for the target tool" }
            },
            "required": ["name", "arguments"]
        }),
    )
}

pub fn recall_result_definition() -> ToolDefinition {
    ToolDefinition::function(
        RECALL_TOOL,
        "Read back the exact text of a trimmed tool result, by the id in its stub, instead of running the tool again.",
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "From the stub, e.g. \"r3\"." },
                "offset": { "type": "integer", "description": "1-indexed line to start at." },
                "limit": { "type": "integer", "description": "Most lines to return." },
                "pattern": { "type": "string", "description": "Only lines with this (not regex), numbered." }
            },
            "required": ["id"]
        }),
    )
}

/// Handle `load_tools({ families: [...] })`: returns tool schemas for each
/// requested family, and names the skills that cover them, which the first
/// call to such a tool would load anyway (`iteration::hold_for_skills`). A
/// tool the turn may not call is left out of its family.
pub fn execute_load_tools(
    args: &Value,
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    external: Option<&Arc<dyn ExternalToolDelegate>>,
    loaded_families: &mut HashSet<String>,
    mcp: &BTreeMap<String, Vec<ToolDefinition>>,
) -> String {
    let families: Vec<String> = args
        .get("families")
        .and_then(|v| v.as_array())
        .map(|arr| {
            // The prompt lists "documents (fs_write_slides, …)": a model may
            // copy the whole label, so only the name before the bracket counts.
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.split(" (").next().unwrap_or(s).trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if families.is_empty() {
        let available: Vec<String> = registry
            .deferred_families()
            .into_iter()
            .chain(mcp.keys().cloned())
            .collect();
        return format!(
            "Error: specify at least one family in 'families'. Available deferred families: {}",
            available.join(", ")
        );
    }

    // As each call is checked (`iteration::gate_call`): what a setting
    // switched off is still there when the turn's window hosts it.
    let may_call = |def: &ToolDefinition| {
        let name = &def.function.name;
        config.is_registry_tool_permitted(name)
            || (config.is_tool_permitted(name) && external.is_some_and(|ext| ext.hosts(name)))
    };
    let mut sections = Vec::new();
    for fam in families {
        let defs = match mcp.get(&fam) {
            Some(defs) => defs.clone(),
            None => {
                let mut defs = registry.definitions_in_family(&fam, external.is_some());
                defs.retain(may_call);
                defs
            }
        };
        if defs.is_empty() {
            sections.push(format!("Family '{fam}': no tools available."));
            continue;
        }
        loaded_families.insert(fam.clone());
        let schema_json = serde_json::to_string_pretty(&defs).unwrap_or_default();
        let mut block = format!(
            "Loaded family '{fam}' ({} tools). Invoke them via use_tool(name, arguments):\n{schema_json}",
            defs.len()
        );
        if let Some(skills) = &config.skills {
            let names: Vec<&str> = defs.iter().map(|d| d.function.name.as_str()).collect();
            for (skill, covered) in skills.unread_covering(&names) {
                block.push_str(&format!(
                    "\n\nThe \"{skill}\" skill covers {}: load it with load_skill before you \
                     call {}.",
                    covered.join(", "),
                    if covered.len() == 1 { "it" } else { "them" }
                ));
            }
        }
        sections.push(block);
    }
    sections.join("\n\n")
}

#[cfg(test)]
mod defer_rule_tests {
    use super::*;
    use crate::inference::{BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode};
    use crate::tools::ToolPolicy;

    fn descriptor(model_id: &str) -> BackendDescriptor {
        BackendDescriptor {
            kind: BackendKind::Remote,
            capability_tier: ModelCapabilityTier::Medium,
            base_url: "http://x".into(),
            api_key: None,
            api_key_error: None,
            model_id: model_id.into(),
            calibration_key: None,
            context_size: 32_768,
            vision: false,
            qwen_tuning: false,
            sampling_family: None,
            discovered_sampling: None,
            reasoning_mode: ReasoningMode::None,
            reasoning_supported: false,
            reasoning_effort: None,
            allow_parallel: false,
            parallel_slots: None,
            model_reasoning: Default::default(),
            lane_model: None,
        }
    }

    fn defers(ui: Value, model: &str) -> bool {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&tmp.path().join("t.db")).unwrap();
        crate::settings::put_section_value(&db, crate::settings::SettingsSection::Ui, &ui).unwrap();
        turn_defers_tools(&db, &descriptor(model))
    }

    #[test]
    fn auto_defers_for_large_and_unsized_models_only() {
        assert!(!defers(json!({}), "qwen3.5-9b"));
        assert!(!defers(json!({ "deferTools": "auto" }), "Qwen3-12B"));
        assert!(defers(json!({}), "Qwen3.8-35B-A3B"));
        assert!(
            defers(json!({}), "some-model"),
            "a size the name doesn't give"
        );
    }

    #[test]
    fn on_and_off_hold_whatever_the_model_and_lean_mode_always_defers() {
        assert!(defers(json!({ "deferTools": "on" }), "qwen3.5-9b"));
        assert!(!defers(json!({ "deferTools": "off" }), "Qwen3.8-35B-A3B"));
        assert!(defers(
            json!({ "deferTools": "off", "leanMode": true }),
            "qwen3.5-9b"
        ));
    }

    #[test]
    fn the_setting_holds_back_the_guides_groups_and_lean_holds_back_all() {
        let medium = |defer| ToolPolicy {
            tier: ModelCapabilityTier::Medium,
            defer,
            ..Default::default()
        };
        assert!(medium(Some(true)).holds_back("email"));
        assert!(!medium(Some(true)).holds_back("memory"));
        assert!(!medium(Some(true)).holds_back("docs"));
        assert!(!medium(Some(false)).holds_back("email"));
        assert!(
            !medium(None).holds_back("email"),
            "a job on a capable model"
        );
        let lean = ToolPolicy {
            tier: ModelCapabilityTier::SmallLean,
            ..Default::default()
        };
        assert!(lean.holds_back("memory") && lean.holds_back("email"));
        let small_without_lean = ToolPolicy {
            defer: Some(false),
            ..lean
        };
        assert!(!small_without_lean.holds_back("email"));
    }

    #[test]
    fn the_families_line_names_the_tools_each_family_holds_back() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&tmp.path().join("t.db")).unwrap();
        let mut registry = ToolRegistry::new();
        crate::tools::registry::register_default_external_schemas(&mut registry);
        let families = held_back_families(
            &db,
            None,
            &registry,
            ModelCapabilityTier::Medium,
            Some(true),
        );
        assert!(
            families.contains(&"documents (fs_write_slides, fs_write_spreadsheet)".to_string()),
            "{families:?}"
        );
        // fs_write_document is always offered, so it isn't named as held back.
        assert!(!families.iter().any(|f| f.contains("fs_write_document")));
    }

    /// A window that runs every tool and hosts only `fs_write_spreadsheet`.
    struct Window;

    #[async_trait::async_trait]
    impl ExternalToolDelegate for Window {
        fn supports(&self, _: &str) -> bool {
            true
        }
        fn hosts(&self, tool_name: &str) -> bool {
            tool_name == "fs_write_spreadsheet"
        }
        async fn execute(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: tokio_util::sync::CancellationToken,
        ) -> Result<crate::tools::ToolOutput, String> {
            Err("not run here".into())
        }
    }

    /// What `load_tools` answers for `family` in a turn set up by `prepare`,
    /// and the families loaded after it.
    fn load(family: &str, prepare: impl FnOnce(&mut AgentTurnConfig)) -> (String, HashSet<String>) {
        let mut registry = ToolRegistry::new();
        crate::tools::registry::register_default_external_schemas(&mut registry);
        let mut config = AgentTurnConfig::new("s", "t", descriptor("any"));
        prepare(&mut config);
        let window: Arc<dyn ExternalToolDelegate> = Arc::new(Window);
        let mut loaded = HashSet::new();
        let out = execute_load_tools(
            &json!({ "families": [family] }),
            &config,
            &registry,
            Some(&window),
            &mut loaded,
            &BTreeMap::new(),
        );
        (out, loaded)
    }

    #[test]
    fn load_tools_takes_a_family_copied_with_its_tools() {
        let (out, loaded) = load("documents (fs_write_slides, fs_write_spreadsheet)", |_| {});
        assert!(loaded.contains("documents"), "{loaded:?}");
        assert!(out.contains("fs_write_slides"), "{out}");
    }

    #[test]
    fn load_tools_gives_only_what_the_turn_may_call() {
        let both = ["fs_write_slides", "fs_write_spreadsheet"].map(String::from);
        let (out, _) = load("documents", |c| c.denied_tools.extend(both.clone()));
        assert!(!out.contains("fs_write_slides"), "{out}");
        assert!(!out.contains("fs_write_spreadsheet"), "{out}");

        // Off in Settings, but this turn's window hosts one of them.
        let (out, _) = load("documents", |c| c.switched_off_tools.extend(both));
        assert!(!out.contains("fs_write_slides"), "{out}");
        assert!(out.contains("fs_write_spreadsheet"), "{out}");
    }
}
