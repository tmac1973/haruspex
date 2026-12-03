//! Bridges connected [`McpSupervisor`] servers into `haruspex_core::tools::ToolRegistry`.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use haruspex_core::tools::{McpToolBridge, ToolDefinition, ToolOutput};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use super::types::{McpCallOutcome, McpToolDescriptor};
use super::McpSupervisor;

/// Caches discovered MCP tool schemas per server and routes `mcp__<server>__<tool>`
/// calls from `haruspex-core` turns to [`McpSupervisor`].
pub struct SupervisorMcpBridge {
    app: AppHandle,
    tools_by_server: RwLock<BTreeMap<String, Vec<ToolDefinition>>>,
}

impl SupervisorMcpBridge {
    pub fn new(app: AppHandle) -> Arc<Self> {
        Arc::new(Self {
            app,
            tools_by_server: RwLock::new(BTreeMap::new()),
        })
    }

    pub fn set_server_tools(&self, server_id: &str, descriptors: &[McpToolDescriptor]) {
        let defs: Vec<ToolDefinition> = descriptors
            .iter()
            .map(|d| {
                let prefixed = format!("mcp__{}__{}", server_id, d.name);
                let desc = d
                    .description
                    .as_deref()
                    .unwrap_or_else(|| d.title.as_deref().unwrap_or(&d.name));
                ToolDefinition::function(prefixed, desc, d.input_schema.clone())
            })
            .collect();
        if let Ok(mut guard) = self.tools_by_server.write() {
            guard.insert(server_id.to_string(), defs);
        }
    }

    pub fn clear_server(&self, server_id: &str) {
        if let Ok(mut guard) = self.tools_by_server.write() {
            guard.remove(server_id);
        }
    }
}

fn format_mcp_content(content: &Value, structured: Option<&Value>) -> String {
    if let Some(arr) = content.as_array() {
        let parts: Vec<String> = arr
            .iter()
            .map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| item.to_string())
            })
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    if let Some(s) = structured {
        return s.to_string();
    }
    content.to_string()
}

#[async_trait]
impl McpToolBridge for SupervisorMcpBridge {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        self.tools_by_server
            .read()
            .map(|g| g.values().flat_map(|v| v.iter().cloned()).collect())
            .unwrap_or_default()
    }

    async fn call_tool(&self, prefixed_name: &str, args: Value) -> ToolOutput {
        let Some(rest) = prefixed_name.strip_prefix("mcp__") else {
            return ToolOutput::err(format!("Invalid MCP tool name '{prefixed_name}'"));
        };
        let Some((server_id, tool_name)) = rest.split_once("__") else {
            return ToolOutput::err(format!("Invalid MCP tool name '{prefixed_name}'"));
        };
        let arguments = args.as_object().cloned();
        let supervisor = self.app.state::<McpSupervisor>();
        match supervisor
            .call_tool(server_id, tool_name, arguments, None, None)
            .await
        {
            Ok(McpCallOutcome::Complete {
                content,
                structured_content,
                is_error,
            }) => {
                let text = format_mcp_content(&content, structured_content.as_ref());
                if is_error {
                    ToolOutput::err(text)
                } else {
                    ToolOutput::ok(text)
                }
            }
            Ok(McpCallOutcome::InputRequired { .. }) => ToolOutput::err(
                "MCP tool requested interactive input, which is not yet supported in core turns.",
            ),
            Err(e) => ToolOutput::err(format!("MCP tool error: {e}")),
        }
    }
}
