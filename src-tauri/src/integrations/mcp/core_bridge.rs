//! Bridges connected [`McpSupervisor`] servers into `haruspex_core::tools::ToolRegistry`.
//!
//! Core decides how a call runs (`haruspex_core::tools::mcp`); this keeps what
//! it needs to know about each server's tools and makes the round trips.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use haruspex_core::tools::mcp::{
    offered_description, McpInputRequest, McpRound, McpToolBridge, McpToolInfo,
};
use haruspex_core::tools::ToolDefinition;
use serde_json::{Map, Value};

use super::types::{McpCallOutcome, McpToolDescriptor};
use super::McpSupervisor;

/// One server's tools: as the model is offered them, and as core runs them.
struct ServerTools {
    offered: Vec<ToolDefinition>,
    by_name: HashMap<String, McpToolInfo>,
}

/// Caches discovered MCP tools per server and routes `mcp__<server>__<tool>`
/// calls from `haruspex-core` turns directly to [`McpSupervisor`] (no `AppHandle` needed).
pub struct SupervisorMcpBridge {
    supervisor: McpSupervisor,
    servers: RwLock<BTreeMap<String, ServerTools>>,
}

impl SupervisorMcpBridge {
    pub fn new(supervisor: McpSupervisor) -> Arc<Self> {
        Arc::new(Self {
            supervisor,
            servers: RwLock::new(BTreeMap::new()),
        })
    }

    /// Record `server_id`'s tools. `label` is its name in Settings → MCP
    /// servers; without one the id stands in.
    pub fn set_server_tools(
        &self,
        server_id: &str,
        label: Option<&str>,
        descriptors: &[McpToolDescriptor],
    ) {
        let label = label
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .unwrap_or(server_id);
        let mut offered = Vec::new();
        let mut by_name = HashMap::new();
        for d in descriptors {
            let prefixed = format!("mcp__{server_id}__{}", d.name);
            let description = d.description.as_deref().or(d.title.as_deref());
            offered.push(ToolDefinition::function(
                prefixed.clone(),
                offered_description(description, &d.name, label),
                d.input_schema.clone(),
            ));
            by_name.insert(
                prefixed,
                McpToolInfo {
                    server_id: server_id.to_string(),
                    server_label: label.to_string(),
                    tool_name: d.name.clone(),
                    title: d.title.clone(),
                    description: d.description.clone(),
                    read_only: d
                        .annotations
                        .as_ref()
                        .and_then(|a| a.read_only_hint)
                        .unwrap_or(false),
                    input_schema: d.input_schema.clone(),
                },
            );
        }
        if let Ok(mut guard) = self.servers.write() {
            guard.insert(server_id.to_string(), ServerTools { offered, by_name });
        }
    }

    pub fn clear_server(&self, server_id: &str) {
        if let Ok(mut guard) = self.servers.write() {
            guard.remove(server_id);
        }
    }
}

#[async_trait]
impl McpToolBridge for SupervisorMcpBridge {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        self.servers
            .read()
            .map(|g| g.values().flat_map(|s| s.offered.iter().cloned()).collect())
            .unwrap_or_default()
    }

    fn tool_info(&self, prefixed_name: &str) -> Option<McpToolInfo> {
        let server_id = prefixed_name.strip_prefix("mcp__")?.split_once("__")?.0;
        self.servers
            .read()
            .ok()?
            .get(server_id)?
            .by_name
            .get(prefixed_name)
            .cloned()
    }

    async fn call_round(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        input_responses: Option<Map<String, Value>>,
        request_state: Option<String>,
    ) -> Result<McpRound, String> {
        let outcome = self
            .supervisor
            .call_tool(
                server_id,
                tool_name,
                args.as_object().cloned(),
                input_responses.map(|m| m.into_iter().collect()),
                request_state,
            )
            .await?;
        Ok(match outcome {
            McpCallOutcome::Complete {
                content,
                structured_content,
                is_error,
            } => McpRound::Complete {
                content,
                structured: structured_content,
                is_error,
            },
            McpCallOutcome::InputRequired {
                requests,
                request_state,
            } => McpRound::InputRequired {
                requests: requests
                    .into_iter()
                    .map(|r| McpInputRequest {
                        key: r.key,
                        payload: r.payload,
                    })
                    .collect(),
                request_state,
            },
        })
    }

    async fn server_folder(&self, server_id: &str) -> Option<std::path::PathBuf> {
        self.supervisor.folder(server_id).await
    }
}
