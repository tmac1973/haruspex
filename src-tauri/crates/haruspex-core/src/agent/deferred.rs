//! Deferred tool loading (`load_tools`, `use_tool`, `recall_result`) for small-lean tiers.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::agent::context_budget::{RecallArchive, RECALL_TOOL};
use crate::tools::{ToolDefinition, ToolRegistry};

pub const LOAD_TOOLS_NAME: &str = "load_tools";
pub const USE_TOOL_NAME: &str = "use_tool";

pub fn load_tools_definition() -> ToolDefinition {
    ToolDefinition::function(
        LOAD_TOOLS_NAME,
        "Load schemas (and covering skill instructions) for one or more deferred tool families so you can call them via use_tool.",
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
        "Read back a previously trimmed tool result verbatim by its archive id (e.g. 'r1').",
        json!({
            "type": "object",
            "properties": {
                "id": { "type": "string", "description": "Archive id from the trim stub" }
            },
            "required": ["id"]
        }),
    )
}

/// Handle `load_tools({ families: [...] })`: returns tool schemas for each requested
/// family and inlines any covering skill doc from `skill_docs` so the model immediately
/// has both the schema and workflow guidance in one round-trip.
pub fn execute_load_tools(
    args: &Value,
    registry: &ToolRegistry,
    external_available: bool,
    loaded_families: &mut HashSet<String>,
    loaded_skills: &mut HashSet<String>,
    skill_docs: &HashMap<String, String>,
) -> String {
    let families: Vec<String> = args
        .get("families")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if families.is_empty() {
        let available: Vec<String> = registry.deferred_families().keys().cloned().collect();
        return format!(
            "Error: specify at least one family in 'families'. Available deferred families: {}",
            available.join(", ")
        );
    }

    let deferred_meta = registry.deferred_families();
    let mut sections = Vec::new();
    for fam in families {
        let defs = registry.definitions_in_family(&fam, external_available);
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
        if let Some(Some(skill_slug)) = deferred_meta.get(&fam) {
            if let Some(doc) = skill_docs.get(skill_slug) {
                loaded_skills.insert(skill_slug.clone());
                block.push_str(&format!(
                    "\n\n<skill name=\"{skill_slug}\">\n{doc}\n</skill>"
                ));
            }
        }
        sections.push(block);
    }
    sections.join("\n\n")
}

/// Handle `recall_result({ id })`.
pub fn execute_recall_result(args: &Value, archive: &RecallArchive) -> String {
    let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
        return "Error: missing required argument 'id'".into();
    };
    match archive.get(id) {
        Some((label, text)) => format!("[Recalled result {id} ({label})]\n{text}"),
        None => format!("Error: no archived result found with id '{id}'"),
    }
}
