//! Speaking MCP to a supervised server, across both protocol eras.
//!
//! # Two eras, one client
//!
//! The 2026-07-28 revision made MCP stateless: no `initialize` handshake, no
//! session id, with the protocol version and client capabilities travelling in
//! each request's `_meta`. Servers on 2025-11-25 and earlier still require the
//! handshake. Most of the ecosystem is still there, so this client speaks both.
//!
//! rmcp drives the probe and the fallback ([`ClientLifecycleMode::Auto`]), and
//! it gets the subtleties right that are easy to get wrong: a recognised modern
//! error such as `UnsupportedProtocolVersionError` identifies a *modern* server
//! and triggers a version retry rather than a fallback, and the fallback itself
//! is not keyed to any one error code, because legacy servers answer an unknown
//! pre-`initialize` method with `-32601`, with `-32602`, or with silence.
//!
//! What is ours is the policy: always probing rather than assuming, caching the
//! era per server, surfacing it, and the tests that hold each branch down.
//!
//! **Always probe.** A modern-only client technically need not, but the spec
//! recommends it anyway: some legacy servers do not check that a request
//! arrives after `initialize`, and would process an era-ambiguous `tools/call`
//! under legacy semantics. Probing turns that into a deterministic failure.
//!
//! # What dual-era does not extend to
//!
//! Connect, `tools/list` and `tools/call`. Nothing else.
//!
//! The interactive path is modern-only. A legacy server asks for input by
//! sending its own request (`elicitation/create`, `sampling/createMessage`,
//! `roots/list`); a modern one returns an `input_required` result and waits to
//! be called again. Supporting both would mean two question paths feeding one
//! modal — the real duplication in this phase, and the one worth refusing. So
//! [`HaruspexClient`] answers every server-initiated request with an error
//! naming the reason, which fails that tool call and leaves the server running.
//! When the ecosystem is majority-modern, retiring legacy support is deleting
//! the fallback arm and its fixture.
//!
//! # Who hears that we can answer
//!
//! A modern server may only ask a client that declares `elicitation`, and
//! capabilities travel with each request. So it is declared on the calls of a
//! turn with somebody there to answer ([`McpSession::call_tool`]'s `can_ask`)
//! and on nothing else: a job's call looks like that of a client that can't be
//! asked, and the server falls back or refuses at once. A legacy server is
//! told once, at the handshake, and is never told we can.
//!
//! # Why the MRTR loop is not here
//!
//! rmcp offers `call_tool`, which drives MRTR rounds itself by calling back
//! into this handler. This module deliberately uses `call_tool_once` instead
//! and returns [`McpCallOutcome::InputRequired`] to its caller.
//!
//! The question has to reach a person, and the machinery for that already
//! exists one layer up, in core's `InteractionDelegate` and the window's
//! question dialog. Both loops (core's `tools::mcp`, the window's `mcp.ts`)
//! read the server's form with core's `tools::mcp::elicit`.

use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CallToolResponse, CallToolResult,
    CancelledNotificationParam, ClientCapabilities, ClientConfig, ClientRequest,
    ElicitRequestParams, ElicitationCapability, FormElicitationCapability, Implementation,
    InputRequest, ProtocolVersion, RequestId, RequestMetaObject, ServerResult,
};
use rmcp::service::{NotificationContext, Peer, PeerRequestOptions, RunningService, ServiceError};
use rmcp::transport::TokioChildProcess;
use rmcp::{
    ClientHandler, ClientLifecycleMode, ClientServiceExt, ErrorData as McpError, RoleClient,
};
use serde_json::Value;
use std::borrow::Cow;
use tokio::sync::mpsc;

use super::types::{
    McpCallOutcome, McpConnectionInfo, McpInputRequest, McpProtocolEra, McpToolAnnotations,
    McpToolDescriptor,
};

/// Protocol versions this client offers, newest first. rmcp picks the newest
/// the server also supports.
fn preferred_versions() -> Vec<ProtocolVersion> {
    vec![ProtocolVersion::V_2026_07_28]
}

/// The version used when a probe proves the server is handshake-era.
fn legacy_version() -> ProtocolVersion {
    ProtocolVersion::V_2025_11_25
}

/// The message a legacy server's server-initiated request fails with.
///
/// Written for the model, which is what receives it: it has to be able to tell
/// the user something true without knowing what MCP is.
const LEGACY_INTERACTION_REFUSAL: &str =
    "This server asked a question using the older MCP protocol, which Haruspex does not \
     support. Only servers on the 2026-07-28 revision can ask questions mid-call. Try \
     again with different arguments, or tell the user the server needs updating.";

/// Our end of the connection.
///
/// Carries client identity and capabilities, and refuses every server-initiated
/// request — see the module docs on why the interactive path is modern-only.
///
/// It also carries the server's id and a channel, because a notification
/// arrives with no indication of who sent it: rmcp hands the handler the
/// notification, and one handler belongs to one session, so the id has to be
/// baked in here to be recoverable at all.
#[derive(Clone, Debug)]
pub struct HaruspexClient {
    server_id: String,
    /// Where `notifications/tools/list_changed` goes. `None` in tests and for
    /// any caller that does not care, which keeps the session usable without a
    /// running Tauri app.
    tools_changed: Option<mpsc::UnboundedSender<String>>,
}

impl HaruspexClient {
    pub fn new(server_id: String, tools_changed: Option<mpsc::UnboundedSender<String>>) -> Self {
        Self {
            server_id,
            tools_changed,
        }
    }

    fn refuse(what: &str) -> McpError {
        McpError::invalid_request(
            Cow::Owned(format!("{LEGACY_INTERACTION_REFUSAL} (requested: {what})")),
            None,
        )
    }
}

impl ClientHandler for HaruspexClient {
    fn get_info(&self) -> ClientConfig {
        // No `sampling` or `roots` capability is declared, so a well-behaved
        // server will not ask for them at all. The refusals below are for
        // servers that ask anyway. `elicitation` is declared per call.
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("haruspex", env!("CARGO_PKG_VERSION")),
        )
        .with_protocol_version(ProtocolVersion::V_2026_07_28)
    }

    async fn create_elicitation(
        &self,
        _params: rmcp::model::ElicitRequestParams,
        _context: rmcp::service::RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ElicitResult, McpError> {
        Err(Self::refuse("elicitation/create"))
    }

    // Sampling and roots are deprecated by SEP-2577 and will be removed. They
    // are overridden anyway, and precisely because they are deprecated: a
    // legacy server may still ask, and an unanswered request is a hung tool
    // call. These go away with the legacy arm.
    #[allow(deprecated)]
    async fn create_message(
        &self,
        _params: rmcp::model::CreateMessageRequestParams,
        _context: rmcp::service::RequestContext<RoleClient>,
    ) -> Result<rmcp::model::CreateMessageResult, McpError> {
        Err(Self::refuse("sampling/createMessage"))
    }

    #[allow(deprecated)]
    async fn list_roots(
        &self,
        _context: rmcp::service::RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ListRootsResult, McpError> {
        Err(Self::refuse("roots/list"))
    }

    /// The server's toolset changed; whoever is listening should re-list.
    ///
    /// Only the id is sent. Re-listing here would mean a `tools/list` from
    /// inside a notification handler while the caller holds no lock and wants
    /// no result, and the answer still has to reach the frontend registry to
    /// mean anything — so the work belongs to whoever owns that registry.
    ///
    /// Godot's server is the forcing case: it gates 27 of its 29 toolsets off
    /// and reveals them when the model calls `godot_enable_toolset`, firing
    /// exactly this notification. Ignoring it leaves the newly enabled tools
    /// invisible until the server is restarted.
    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        if let Some(tx) = &self.tools_changed {
            // A closed receiver means the app is shutting down. Nothing to do
            // and nothing worth logging.
            let _ = tx.send(self.server_id.clone());
        }
    }
}

/// A live MCP session over one supervised child process.
pub struct McpSession {
    service: RunningService<RoleClient, HaruspexClient>,
    info: McpConnectionInfo,
}

impl McpSession {
    /// Negotiate with a server over an already-spawned transport.
    ///
    /// The transport is consumed: from here on the child's stdin/stdout belong
    /// to rmcp, which is why the supervisor hands ownership over rather than
    /// keeping a copy.
    pub async fn connect(
        transport: TokioChildProcess,
        client: HaruspexClient,
    ) -> Result<Self, String> {
        Self::negotiate(transport, client).await
    }

    /// Negotiate with a server reached over HTTP.
    ///
    /// Identical from here up: the transport is the only difference, and the
    /// dual-era logic, discovery and tool calls are all unchanged. A remote
    /// legacy server gets the `initialize` handshake and its `Mcp-Session-Id`;
    /// a modern one gets per-request `_meta` and the `MCP-Protocol-Version`
    /// header. rmcp sends whichever the negotiation settled on.
    ///
    /// `signed_in` carries a browser sign-in's tokens (`oauth.rs`) when the
    /// server uses one.
    pub async fn connect_http(
        config: &super::http::HttpConfig,
        signed_in: Option<rmcp::transport::auth::AuthorizationManager>,
        proxy: Option<&crate::proxy::ProxyConfig>,
        proxy_use: crate::proxy::ProxyUse,
        client: HaruspexClient,
    ) -> Result<Self, String> {
        match signed_in {
            Some(manager) => {
                let transport =
                    super::http::signed_in_transport(config, manager, proxy, proxy_use)?;
                Self::negotiate(transport, client).await
            }
            None => {
                Self::negotiate(super::http::transport(config, proxy, proxy_use)?, client).await
            }
        }
    }

    async fn negotiate<T, E, A>(transport: T, client: HaruspexClient) -> Result<Self, String>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let service = client
            .serve_with_lifecycle(
                transport,
                ClientLifecycleMode::Auto {
                    preferred_versions: preferred_versions(),
                    legacy_version: Some(legacy_version()),
                },
            )
            .await
            .map_err(|e| format!("MCP negotiation failed: {e}"))?;

        let info = connection_info(&service)?;
        Ok(Self { service, info })
    }

    pub fn info(&self) -> &McpConnectionInfo {
        &self.info
    }

    /// Every tool the server publishes, paginated to exhaustion.
    pub async fn list_tools(&self) -> Result<Vec<McpToolDescriptor>, String> {
        let tools = self
            .service
            .list_all_tools()
            .await
            .map_err(|e| format!("tools/list failed: {e}"))?;
        Ok(tools.iter().map(describe_tool).collect())
    }

    /// One `tools/call` round trip.
    ///
    /// Returns [`McpCallOutcome::InputRequired`] rather than driving the MRTR
    /// retry; see the module docs. `input_responses` and `request_state` carry
    /// the previous round's answers back. `can_ask` tells the server that
    /// somebody is there to answer a question.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Option<serde_json::Map<String, Value>>,
        input_responses: Option<std::collections::BTreeMap<String, Value>>,
        request_state: Option<String>,
        can_ask: bool,
    ) -> Result<McpCallOutcome, String> {
        let mut params = CallToolRequestParams::new(name.to_string());
        params.arguments = arguments;
        params.input_responses = input_responses;
        params.request_state = request_state;

        let reply = match self.call_once(params.clone(), can_ask).await {
            // rmcp sends a tool's `x-mcp-header` arguments as `Mcp-Param-*`
            // headers from a cache it fills from `tools/list` replies, but a
            // streamed reply that the stream's end overtakes skips that cache
            // (`drain_queued_stream_messages`, rmcp 3.5–3.12). The server
            // then refuses the call before running it, so listing the tools
            // again, which refills the cache, and retrying once is safe even
            // for a tool that writes. Seen with GitHub's hosted server (#1452);
            // reported as modelcontextprotocol/rust-sdk#1520. Drop this once
            // an rmcp release caches tools in the drain path too.
            Err(e) if is_param_header_mismatch(&e) => {
                log::warn!("mcp: {name} was refused for missing parameter headers; retrying");
                let _ = self.service.list_all_tools().await;
                self.call_once(params, can_ask).await
            }
            other => other,
        };
        let reply = reply.map_err(|e| {
            if !can_ask && wants_to_ask(&e) {
                NOBODY_TO_ASK.to_string()
            } else {
                format!("tools/call failed: {e}")
            }
        })?;
        match reply {
            CallToolResponse::Complete(result) => Ok(McpCallOutcome::Complete {
                content: serde_json::to_value(&result.content).unwrap_or(Value::Null),
                structured_content: result.structured_content.clone(),
                is_error: result.is_error.unwrap_or(false),
            }),
            CallToolResponse::InputRequired(result) => Ok(McpCallOutcome::InputRequired {
                requests: result
                    .input_requests
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(key, request)| describe_input_request(key, request))
                    .collect(),
                request_state: result.request_state,
            }),
            // SEP-2663 tasks are an extension this client does not declare, so
            // a server returning one is not answering the question we asked.
            CallToolResponse::Task(_) => {
                Err("server replied with a task handle, which Haruspex does not support".into())
            }
            // `CallToolResponse` is #[non_exhaustive]: a future revision can
            // add a reply shape. Refusing it beats guessing at its meaning.
            other => Err(format!(
                "server replied with an unsupported result: {other:?}"
            )),
        }
    }

    /// rmcp's `call_tool_once`, saying that we take questions when `can_ask`
    /// and the server reads capabilities per request. rmcp has no such call
    /// that also tells the server when it is dropped, hence the guard.
    async fn call_once(
        &self,
        params: CallToolRequestParams,
        can_ask: bool,
    ) -> Result<CallToolResponse, ServiceError> {
        if !can_ask || self.info.era != McpProtocolEra::Modern {
            return self.service.call_tool_once(params).await;
        }
        let mut meta = RequestMetaObject::new();
        meta.set_client_capabilities(asking_capabilities());
        let handle = self
            .service
            .send_request_with_option(
                ClientRequest::CallToolRequest(CallToolRequest::new(params)),
                PeerRequestOptions::no_options().with_meta(meta),
            )
            .await?;
        let mut abandoned = CancelOnDrop {
            peer: handle.peer.clone(),
            id: Some(handle.id.clone()),
        };
        let result = handle.await_response().await;
        abandoned.id = None;
        match result? {
            ServerResult::CallToolResult(r) => Ok(CallToolResponse::Complete(r)),
            ServerResult::InputRequiredResult(r) => Ok(CallToolResponse::InputRequired(r)),
            ServerResult::CreateTaskResult(r) => Ok(CallToolResponse::Task(r)),
            other if is_contentless(&other) => {
                Ok(CallToolResponse::Complete(CallToolResult::default()))
            }
            _ => Err(ServiceError::UnexpectedResponse),
        }
    }

    /// Close the session, taking the child down with it.
    pub async fn shutdown(self) {
        if let Err(e) = self.service.cancel().await {
            log::warn!("mcp: session shutdown was not clean: {e}");
        }
    }
}

/// A call the server refused, before running it, because the `Mcp-Param-*`
/// headers its arguments call for were missing (`-32020`).
fn is_param_header_mismatch(e: &rmcp::ServiceError) -> bool {
    matches!(e, rmcp::ServiceError::McpError(d) if d.code == rmcp::model::ErrorCode::HEADER_MISMATCH)
}

/// What a call that `can_ask` declares: forms. Not `url`, which sends the
/// user to a page of the server's and needs a consent step of its own.
fn asking_capabilities() -> ClientCapabilities {
    let mut capabilities = ClientCapabilities::default();
    capabilities.elicitation =
        Some(ElicitationCapability::default().with_form(FormElicitationCapability::default()));
    capabilities
}

/// What a call fails with when the server has to ask and nobody is there.
const NOBODY_TO_ASK: &str = "it needs to ask the user something, and nobody is available to \
     answer it here. Continue without this tool.";

/// The server refused the call because it has to ask, and the call didn't
/// declare that it may (`-32021`, which names what is missing).
fn wants_to_ask(e: &ServiceError) -> bool {
    let ServiceError::McpError(d) = e else {
        return false;
    };
    let needs = d
        .data
        .as_ref()
        .and_then(|data| data.pointer("/requiredCapabilities/elicitation"));
    d.code == rmcp::model::ErrorCode::MISSING_REQUIRED_CLIENT_CAPABILITY && needs.is_some()
}

/// A finished call that says nothing: rmcp takes one for a complete result.
fn is_contentless(result: &ServerResult) -> bool {
    matches!(serde_json::to_value(result), Ok(Value::Object(fields))
        if fields.keys().all(|k| k == "_meta" || k == "resultType"))
}

/// Tells the server to stop working on a call whose caller has gone (the
/// turn was stopped), as rmcp's own `call_tool_once` does.
struct CancelOnDrop {
    peer: Peer<RoleClient>,
    /// `None` once the reply is here.
    id: Option<RequestId>,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let (Some(id), Ok(runtime)) = (self.id.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let peer = self.peer.clone();
        runtime.spawn(async move {
            let param = CancelledNotificationParam::new(
                Some(id),
                Some("request abandoned by the caller".into()),
            );
            let _ = peer.notify_cancelled(param).await;
        });
    }
}

/// Read back what the negotiation settled on.
///
/// The era is derived from the negotiated version rather than tracked
/// separately: the version *is* the era, and a second field recording it would
/// be a second source of truth that could disagree.
fn connection_info(
    service: &RunningService<RoleClient, HaruspexClient>,
) -> Result<McpConnectionInfo, String> {
    let peer = service
        .peer_info()
        .ok_or("server did not report its protocol version")?;
    let version = peer.protocol_version.clone();
    Ok(McpConnectionInfo {
        era: era_of(&version),
        protocol_version: version.as_str().to_string(),
        server_name: peer.server_info.as_ref().map(|i| i.name.clone()),
        server_version: peer.server_info.as_ref().map(|i| i.version.clone()),
        instructions: peer.instructions.clone(),
    })
}

/// Classify a negotiated version.
///
/// Anything from 2026-07-28 onwards is modern. Comparison is on the date string
/// because that is what the spec versions are, and it sorts correctly as text —
/// which keeps a future revision modern by default rather than silently
/// dropping to the handshake path.
pub fn era_of(version: &ProtocolVersion) -> McpProtocolEra {
    if version.as_str() >= "2026-07-28" {
        McpProtocolEra::Modern
    } else {
        McpProtocolEra::Legacy
    }
}

/// Project one rmcp tool onto the frontend shape.
///
/// Annotations are copied field by field with no defaulting: absent stays
/// absent, all the way to the approval gate.
fn describe_tool(tool: &rmcp::model::Tool) -> McpToolDescriptor {
    McpToolDescriptor {
        name: tool.name.to_string(),
        title: tool.title.clone(),
        description: tool.description.as_ref().map(|d| d.to_string()),
        input_schema: serde_json::to_value(tool.input_schema.as_ref()).unwrap_or(Value::Null),
        annotations: tool.annotations.as_ref().map(|a| McpToolAnnotations {
            title: a.title.clone(),
            read_only_hint: a.read_only_hint,
            destructive_hint: a.destructive_hint,
            idempotent_hint: a.idempotent_hint,
            open_world_hint: a.open_world_hint,
        }),
    }
}

fn describe_input_request(key: String, request: InputRequest) -> McpInputRequest {
    // The payload's own object keys are sorted, which would ask a form's
    // fields in the wrong order.
    let field_order = match &request {
        InputRequest::Elicitation(r) => match &r.params {
            ElicitRequestParams::FormElicitationParams {
                requested_schema, ..
            } => requested_schema.property_order.clone().unwrap_or_default(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let payload = serde_json::to_value(&request).unwrap_or(Value::Null);
    let method = payload
        .get("method")
        .and_then(|m| m.as_str())
        .map(str::to_string);
    McpInputRequest {
        key,
        method,
        payload,
        field_order,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_header_mismatch_is_retried() {
        let refused = rmcp::ServiceError::McpError(McpError::new(
            rmcp::model::ErrorCode::HEADER_MISMATCH,
            "header mismatch: missing Mcp-Param-owner header for parameter \"owner\"",
            None,
        ));
        assert!(is_param_header_mismatch(&refused));
        let other = rmcp::ServiceError::McpError(McpError::new(
            rmcp::model::ErrorCode::INVALID_PARAMS,
            "unknown tool",
            None,
        ));
        assert!(!is_param_header_mismatch(&other));
        assert!(!is_param_header_mismatch(
            &rmcp::ServiceError::TransportClosed
        ));
    }

    /// `ProtocolVersion` has no public constructor for an arbitrary string —
    /// it only deserializes into one — which is how a revision rmcp has never
    /// heard of actually arrives.
    fn version(s: &str) -> ProtocolVersion {
        serde_json::from_value(serde_json::json!(s)).unwrap()
    }

    #[test]
    fn the_current_revision_and_anything_later_is_modern() {
        assert_eq!(
            era_of(&ProtocolVersion::V_2026_07_28),
            McpProtocolEra::Modern
        );
        // A revision we have never heard of but which post-dates the stateless
        // change must not silently drop to the handshake path.
        assert_eq!(era_of(&version("2027-03-01")), McpProtocolEra::Modern);
    }

    #[test]
    fn everything_before_the_stateless_change_is_legacy() {
        assert_eq!(
            era_of(&ProtocolVersion::V_2025_11_25),
            McpProtocolEra::Legacy
        );
        assert_eq!(
            era_of(&ProtocolVersion::V_2025_06_18),
            McpProtocolEra::Legacy
        );
        assert_eq!(era_of(&version("2024-11-05")), McpProtocolEra::Legacy);
    }

    #[test]
    fn we_offer_only_the_modern_version_and_fall_back_to_one_legacy_one() {
        // Offering several modern versions would give rmcp's retry loop more
        // than one shot at a version mismatch; the plan bounds it at one.
        assert_eq!(preferred_versions(), vec![ProtocolVersion::V_2026_07_28]);
        assert_eq!(legacy_version(), ProtocolVersion::V_2025_11_25);
    }

    #[test]
    fn the_client_declares_no_capability_it_intends_to_refuse() {
        // Declaring sampling or roots and then erroring on every call would be
        // a lie told at negotiation time. A server that reads our capabilities
        // should not ask in the first place.
        let info = HaruspexClient::new("s1".into(), None).get_info();
        assert!(info.capabilities.sampling.is_none());
        assert!(info.capabilities.roots.is_none());
        assert_eq!(info.client_info.name, "haruspex");
        assert_eq!(info.protocol_version, ProtocolVersion::V_2026_07_28);
    }

    #[test]
    fn a_refusal_names_the_era_and_the_method() {
        let err = HaruspexClient::refuse("elicitation/create");
        let message = err.message.to_string();
        assert!(
            message.contains("older MCP protocol"),
            "the model has to be able to explain this: {message}"
        );
        assert!(message.contains("2026-07-28"));
        assert!(message.contains("elicitation/create"));
    }

    #[test]
    fn annotations_are_carried_through_verbatim_including_their_absence() {
        let annotations =
            rmcp::model::ToolAnnotations::from_raw(None, Some(true), None, Some(true), None);
        let annotated = rmcp::model::Tool::new(
            "read_thing",
            "Read a thing",
            std::sync::Arc::new(serde_json::Map::new()),
        )
        .annotate(annotations);
        let described = describe_tool(&annotated);
        let a = described.annotations.expect("annotations were present");
        assert_eq!(a.read_only_hint, Some(true));
        assert_eq!(a.idempotent_hint, Some(true));
        // The two the server did not send must stay unsent, not become false.
        assert_eq!(a.destructive_hint, None);
        assert_eq!(a.open_world_hint, None);

        let bare = rmcp::model::Tool::new(
            "read_thing",
            "Read a thing",
            std::sync::Arc::new(serde_json::Map::new()),
        );
        assert!(
            describe_tool(&bare).annotations.is_none(),
            "no annotations at all is a different statement from empty annotations"
        );
    }

    #[test]
    fn an_input_request_keeps_its_key_and_payload_intact() {
        let payload = serde_json::json!({
            "method": "elicitation/create",
            "params": {
                "message": "Which project?",
                "requestedSchema": {
                    "type": "object",
                    "properties": { "project": { "type": "string", "title": "Project" } },
                    "required": ["project"]
                }
            }
        });
        let request: InputRequest = serde_json::from_value(payload.clone()).unwrap();
        let described = describe_input_request("q1".into(), request);
        assert_eq!(described.key, "q1");
        assert_eq!(described.method.as_deref(), Some("elicitation/create"));
        assert_eq!(
            described
                .payload
                .get("params")
                .and_then(|p| p.get("message")),
            Some(&serde_json::json!("Which project?")),
            "the question text must survive to whoever renders it"
        );
    }
}
