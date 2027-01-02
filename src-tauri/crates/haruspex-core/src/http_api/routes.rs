//! Unified Axum HTTP/SSE router operating directly on `Arc<HaruspexCore>`
//! for Owner Web UI, Guest-scoped Web UI, and 2-hop Rust↔Rust peer routing.

use crate::http_api::rpc_util::user_db;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{AppendHeaders, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::AgentTurnConfig;
use crate::chat::{ChatSendTurnRequest, ChatTurnService};
use crate::code::CodeTurnService;
use crate::core::HaruspexCore;
use crate::http_api::auth::{
    build_clear_session_cookie, build_owner_cookie, build_session_cookie, AuthConfig,
};
use crate::http_api::media::{get_media, EmptyMediaResolver, MediaResolver};
use crate::http_api::rpc_dispatch::handle_rpc;
use crate::http_api::rpc_shell::ShellPtyBridge;
use crate::http_api::sse::{event_stream, StreamAccess};
use crate::http_api::web_interaction::WebInteractionDelegate;
use crate::jobs::JobRunner;
use crate::services::home::build_home_snapshot;
use crate::shell::ShellTurnService;
use crate::tools::HeadlessInteractionDelegate;

#[derive(Clone)]
pub struct HttpApiState {
    pub core: Arc<HaruspexCore>,
    pub chat: Arc<ChatTurnService>,
    pub code: Option<Arc<CodeTurnService>>,
    pub shell: Option<Arc<ShellTurnService>>,
    pub shell_pty: Option<Arc<dyn ShellPtyBridge>>,
    /// The browser pages that are there, whose shells end after them.
    pub pages: crate::http_api::Pages,
    pub jobs: Arc<JobRunner>,
    pub auth: AuthConfig,
    pub web_interaction: WebInteractionDelegate,
    pub media: Arc<dyn MediaResolver>,
    pub uploads: Arc<dyn crate::http_api::upload::UploadResolver>,
    pub host_rpc: Arc<dyn crate::http_api::host_rpc::HostRpc>,
    pub speech: Arc<dyn crate::http_api::speech::Speech>,
    pub voice: Arc<dyn crate::http_api::voice::VoiceHost>,
    /// Who holds a spoken conversation now.
    pub(crate) voice_seats: crate::http_api::voice::VoiceSeats,
    pub spa: Option<Arc<dyn crate::http_api::static_spa::SpaAssets>>,
    /// Turns true when the server stops, which ends every event stream and
    /// spoken conversation.
    pub stopping: Option<tokio::sync::watch::Receiver<bool>>,
}

impl HttpApiState {
    pub fn new(
        core: Arc<HaruspexCore>,
        chat: Arc<ChatTurnService>,
        jobs: Arc<JobRunner>,
        auth: AuthConfig,
    ) -> Self {
        let web_interaction = WebInteractionDelegate::new(core.events.clone());
        Self {
            core,
            chat,
            code: None,
            shell: None,
            shell_pty: None,
            pages: Default::default(),
            jobs,
            auth,
            web_interaction,
            media: Arc::new(EmptyMediaResolver),
            uploads: Arc::new(crate::http_api::upload::NoUploads),
            host_rpc: Arc::new(crate::http_api::host_rpc::NoHostRpc),
            speech: Arc::new(crate::http_api::speech::NoSpeech),
            voice: Arc::new(crate::http_api::voice::NoVoice),
            voice_seats: Default::default(),
            spa: None,
            stopping: None,
        }
    }

    /// Ask the browsers' questions through `prompts`, which outlives this
    /// state: the desktop's window answers them too, also once the server has
    /// stopped. Before [`Self::with_code`], which keeps a handle of it.
    pub fn with_prompts(mut self, prompts: WebInteractionDelegate) -> Self {
        self.web_interaction = prompts;
        self
    }

    /// The Code turn service, whose notice turns ask this API's browsers
    /// (`code::notice_prompts`).
    pub fn with_code(mut self, code: Arc<CodeTurnService>) -> Self {
        let web = self.web_interaction.clone();
        code.set_notice_prompts(Arc::new(move |user| Arc::new(web.for_user(user))));
        self.code = Some(code);
        self
    }

    pub fn with_shell(mut self, shell: Arc<ShellTurnService>) -> Self {
        self.shell = Some(shell);
        self
    }

    pub fn with_shell_pty(mut self, pty: Arc<dyn ShellPtyBridge>) -> Self {
        self.shell_pty = Some(pty);
        self
    }

    pub fn with_media(mut self, media: Arc<dyn MediaResolver>) -> Self {
        self.media = media;
        self
    }

    pub fn with_uploads(
        mut self,
        uploads: Arc<dyn crate::http_api::upload::UploadResolver>,
    ) -> Self {
        self.uploads = uploads;
        self
    }

    pub fn with_host_rpc(mut self, host_rpc: Arc<dyn crate::http_api::host_rpc::HostRpc>) -> Self {
        self.host_rpc = host_rpc;
        self
    }

    pub fn with_speech(mut self, speech: Arc<dyn crate::http_api::speech::Speech>) -> Self {
        self.speech = speech;
        self
    }

    pub fn with_voice(mut self, voice: Arc<dyn crate::http_api::voice::VoiceHost>) -> Self {
        self.voice = voice;
        self
    }

    /// End every event stream and spoken conversation once `stopping` turns
    /// true.
    pub fn with_stopping(mut self, stopping: tokio::sync::watch::Receiver<bool>) -> Self {
        self.stopping = Some(stopping);
        self
    }

    /// Serve the web client from a folder on disk.
    pub fn with_spa_dir(self, spa_dir: std::path::PathBuf) -> Self {
        self.with_spa_assets(Arc::new(crate::http_api::static_spa::SpaDir(spa_dir)))
    }

    /// Serve the web client from `assets`.
    pub fn with_spa_assets(
        mut self,
        assets: Arc<dyn crate::http_api::static_spa::SpaAssets>,
    ) -> Self {
        self.spa = Some(assets);
        self
    }
}

pub(crate) fn redacted_error(
    core: &HaruspexCore,
    status: StatusCode,
    msg: &str,
) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": core.redactor.redact(msg) })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionBody {
    token: String,
}

async fn auth_create_session(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<AuthSessionBody>,
) -> impl IntoResponse {
    if crate::http_api::auth::cross_site(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cross-site requests are refused" })),
        )
            .into_response();
    }
    let ip = peer_ip.map(|e| e.0 .0);
    if state.auth.is_throttled(ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Too many failed attempts; wait a minute" })),
        )
            .into_response();
    }
    let token = body.token.trim();
    match state.auth.redeem_or_authenticate(token) {
        Some((session_token, role)) => {
            // A pairing code redeemed hands back the device's token; a
            // device's own token signs it in.
            let action = if session_token == token {
                "sign_in"
            } else {
                "pair"
            };
            state.auth.audit(crate::http_api::AuditEvent::new(
                Some(&role),
                ip,
                action,
                crate::db::AuditOutcome::Ok,
            ));
            let cookie = if role.is_owner() {
                build_owner_cookie(&session_token)
            } else {
                build_session_cookie(&session_token)
            };
            (
                StatusCode::OK,
                [(axum::http::header::SET_COOKIE, cookie)],
                Json(session_body(&state, &role)),
            )
                .into_response()
        }
        // The guest link: a guest's cookie, never an owner's.
        None if state.auth.guests().link_matches(token) => {
            crate::http_api::guest_routes::admit(&state, crate::http_api::guests::CameBy::Link)
        }
        None => {
            state.auth.audit(crate::http_api::AuditEvent::new(
                None,
                ip,
                "pair",
                crate::db::AuditOutcome::Refused,
            ));
            state.auth.record_auth_failure(ip);
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid token" })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct LoginBody {
    name: String,
    password: String,
}

/// Sign in with a name and a password, on a server with users. A wrong
/// pair counts toward the address's throttle, as a wrong token does.
async fn auth_login(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> impl IntoResponse {
    if crate::http_api::auth::cross_site(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cross-site requests are refused" })),
        )
            .into_response();
    }
    let ip = peer_ip.map(|e| e.0 .0);
    if state.auth.is_throttled(ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "Too many failed attempts; wait a minute" })),
        )
            .into_response();
    }
    let Some(login) = state.auth.password_login() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "This server has no users to sign in as" })),
        )
            .into_response();
    };
    // Hashing a password takes a while: off the async workers.
    let name = body.name.clone();
    let signed_in = tokio::task::spawn_blocking(move || login.sign_in(&body.name, &body.password))
        .await
        .ok()
        .flatten();
    let outcome = match signed_in {
        Some(_) => crate::db::AuditOutcome::Ok,
        None => crate::db::AuditOutcome::Refused,
    };
    // A refused name is kept only when it is a user's: what was typed may
    // be a password in the wrong box.
    let known = signed_in.is_none() && matches!(state.core.db.user_for_login(&name), Ok(Some(_)));
    state.auth.audit(
        crate::http_api::AuditEvent::new(
            signed_in.as_ref().map(|(_, role)| role),
            ip,
            "sign_in",
            outcome,
        )
        .with_target(known.then_some(name)),
    );
    match signed_in {
        Some((token, role)) => {
            let cookie = build_owner_cookie(&token);
            (
                StatusCode::OK,
                [(axum::http::header::SET_COOKIE, cookie)],
                Json(session_body(&state, &role)),
            )
                .into_response()
        }
        None => {
            state.auth.record_auth_failure(ip);
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Wrong name or password" })),
            )
                .into_response()
        }
    }
}

async fn auth_logout(State(state): State<HttpApiState>, headers: HeaderMap) -> impl IntoResponse {
    if crate::http_api::auth::cross_site(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Cross-site requests are refused" })),
        )
            .into_response();
    }
    // A password sign-in ends on the server too, not only in this browser.
    if let Some(token) = crate::http_api::auth::session_cookie(&headers) {
        if let Some(login) = state.auth.password_login() {
            login.sign_out(&token);
        }
        // A device's token stays good, but not in this browser's other tabs.
        crate::access::signed_out(&token);
    }
    let cookie = build_clear_session_cookie();
    let guest = crate::http_api::guests::Guests::clear_cookie();
    (
        StatusCode::OK,
        // Appended: in a plain array the second would replace the first.
        AppendHeaders([
            (axum::http::header::SET_COOKIE, cookie),
            (axum::http::header::SET_COOKIE, guest),
        ]),
        Json(json!({ "ok": true })),
    )
        .into_response()
}

/// Who the page is, as `GET /api/v1/session` and a sign-in answer it. An owner
/// also learns whether a desktop window runs behind this API (`window`): a
/// server has none, so its page has no window's questions to follow.
fn session_body(state: &HttpApiState, role: &crate::http_api::Role) -> serde_json::Value {
    let mut body = json!(role);
    if role.is_owner() {
        body["window"] = json!(!state.auth.settings_administers());
    }
    if role.user_id().is_some() {
        add_access(state, role, &mut body);
    }
    body
}

/// What Settings → Users gives a server user: the Shell tab's terminal
/// (`shell`; an admin's is the server's own account), and whether they may
/// deploy to App Toolchest (`may_deploy`).
fn add_access(state: &HttpApiState, role: &crate::http_api::Role, body: &mut serde_json::Value) {
    let user = role
        .user_id()
        .and_then(|id| state.core.db.get_user(id).ok().flatten());
    body["shell"] = match &user {
        _ if role.user_id().is_none() || role.may_use_shell() => json!("own"),
        Some(user) => json!(user.shell),
        None => json!("off"),
    };
    // An admin's device that doesn't administer the server may not.
    body["may_deploy"] = json!(user.is_some_and(|u| !u.admin && u.may_deploy));
}

async fn get_session(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let ip = peer_ip.map(|e| e.0 .0);
    match state.auth.authenticate_request_quiet(&headers, ip, true) {
        Ok(role) => {
            let body = Json(session_body(&state, &role));
            // A signed-in browser's cookie runs on from each page load: a
            // password sign-in's as it does on the server, a device's for
            // another year.
            let signed_in = role.user_id().is_some() || role.device_id().is_some();
            match crate::http_api::auth::session_cookie(&headers).filter(|_| signed_in) {
                Some(token) => (
                    StatusCode::OK,
                    [(axum::http::header::SET_COOKIE, build_owner_cookie(&token))],
                    body,
                )
                    .into_response(),
                None => (StatusCode::OK, body).into_response(),
            }
        }
        // Guest chat's "These computers" / "My whole network": a browser that
        // comes in without the link gets a guest's cookie here, the page's
        // first call. Not a failed sign-in, so not counted as one.
        Err(StatusCode::UNAUTHORIZED)
            if ip.is_some_and(|ip| state.auth.guests().trusted(ip, &headers)) =>
        {
            crate::http_api::guest_routes::admit(&state, crate::http_api::guests::CameBy::Computer)
        }
        Err(code) => {
            if code == StatusCode::UNAUTHORIZED
                && crate::http_api::auth::brings_credential(&headers)
            {
                state.auth.record_credential_failure(ip, &headers);
            }
            // The page shows a name and password form when it may sign in.
            let password_login = state.auth.password_login().is_some();
            let body = Json(json!({ "error": "Unauthorized", "passwordLogin": password_login }));
            // A session cookie that no longer works (signed out elsewhere, a
            // new password, another Haruspex on this host: cookies ignore the
            // port) goes, so the page's next calls don't bring it.
            if code == StatusCode::UNAUTHORIZED
                && crate::http_api::auth::session_cookie(&headers).is_some()
            {
                let clear = crate::http_api::auth::build_clear_session_cookie();
                return (code, [(axum::http::header::SET_COOKIE, clear)], body).into_response();
            }
            (code, body).into_response()
        }
    }
}

async fn get_home(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_read() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Owner Read scope required" })),
        )
            .into_response();
    }
    match build_home_snapshot(&user_db!(state, role)) {
        Ok(snap) => (StatusCode::OK, Json(json!(snap))).into_response(),
        Err(e) => {
            redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e).into_response()
        }
    }
}

async fn list_conversations(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    let all = match user_db!(state, role).list_conversations() {
        Ok(v) => v,
        Err(e) => {
            return redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                .into_response()
        }
    };
    let filtered: Vec<_> = all
        .into_iter()
        .filter(|c| role.can_access_conversation(&c.id))
        .collect();
    (StatusCode::OK, Json(json!(filtered))).into_response()
}

async fn get_conversation(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_access_conversation(&id) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response();
    }
    match user_db!(state, role).get_conversation(&id) {
        Ok(conv) => (StatusCode::OK, Json(json!(conv))).into_response(),
        Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebChatSendBody {
    conversation_id: String,
    content: String,
}

async fn chat_send(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<WebChatSendBody>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_drive_conversation(&body.conversation_id) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response();
    }
    if let Err(resp) = crate::http_api::guest_routes::guest_turn_gate(
        &state,
        &role,
        &body.conversation_id,
        &body.content,
    ) {
        return resp;
    }
    let (denied_tools, command_reach) = crate::http_api::rpc_shell::command_policy(&state, &role);
    let req = ChatSendTurnRequest {
        user_id: role.user_id().map(str::to_string),
        denied_tools,
        command_reach,
        conversation_id: body.conversation_id,
        content: body.content,
        workdir: None,
        thinking_enabled: None,
        reasoning_effort: None,
        custom_instructions: None,
        images: None,
        max_iterations: None,
        deep_research: None,
        spoken: None,
    };
    let allowlist = role.guest_allowed_tools().map(|s| s.to_vec());
    // Web turns ALWAYS use WebInteractionDelegate (a guest's through
    // GuestInteraction) and NEVER touch Desktop ExternalToolDelegate.
    match state.chat.send_turn_with_allowlist(
        req,
        Some(crate::http_api::guest_routes::turn_delegate(&state, &role)),
        None,
        allowlist,
    ) {
        Ok(ack) => (StatusCode::OK, Json(json!(ack))).into_response(),
        Err(e) => {
            redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e).into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebChatCancelBody {
    conversation_id: String,
}

async fn chat_cancel(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<WebChatCancelBody>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_drive_conversation(&body.conversation_id) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response();
    }
    let cancelled = state
        .chat
        .turn_belongs_to(role.user_id(), &body.conversation_id)
        && state.chat.cancel_turn(&body.conversation_id);
    (StatusCode::OK, Json(json!({ "cancelled": cancelled }))).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptReplyBody {
    prompt_id: String,
    #[serde(default)]
    #[allow(dead_code)]
    session_id: String,
    payload: Value,
}

async fn prompt_reply(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<PromptReplyBody>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    match state
        .web_interaction
        .resolve_for_role(&body.prompt_id, &role, Ok(body.payload))
    {
        Ok(ok) => (StatusCode::OK, Json(json!({ "resolved": ok }))).into_response(),
        Err(code) => (code, Json(json!({ "error": "Forbidden" }))).into_response(),
    }
}

async fn list_jobs(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_read() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Owner Read scope required" })),
        )
            .into_response();
    }
    match user_db!(state, role).list_jobs() {
        Ok(jobs) => (StatusCode::OK, Json(json!(jobs))).into_response(),
        Err(e) => {
            redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e).into_response()
        }
    }
}

async fn run_job(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_drive() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Drive scope required" })),
        )
            .into_response();
    }
    let scope = crate::http_api::rpc_util::user_scope!(state, role);
    match state.jobs.run_now(&scope, id, "web") {
        Ok(run_id) => (StatusCode::OK, Json(json!({ "runId": run_id }))).into_response(),
        Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
    }
}

async fn get_settings(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    // Read, not Settings: the page needs the settings to draw itself, they
    // reach it with every secret blanked (`redact_for_remote`), and a device
    // with Read already sees every conversation and can read files
    // (`session.readFile`). Changing them takes Settings.
    if !role.can_read() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Owner Read scope required" })),
        )
            .into_response();
    }
    // With the caller's own personal settings laid over the instance's.
    let user = match crate::http_api::rpc_util::user_db_for(&state, &role) {
        Ok(db) => db,
        Err(resp) => return *resp,
    };
    match crate::settings::personal::load_all_frontend_for(&state.core.db, &user) {
        Ok(mut snap) => {
            // Only the MCP servers theirs to use.
            crate::tools::mcp::access::show_servers_in_snapshot(
                &state.core.db,
                role.user_id(),
                &user,
                &mut snap,
            );
            let mut val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
            crate::settings::redact_for_remote(&mut val, &state.core.redactor);
            (StatusCode::OK, Json(val)).into_response()
        }
        Err(e) => {
            redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e).into_response()
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerTurnRequest {
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// Ignored for security: `peer_turn` always uses the host's configured
    /// inference backend rather than an arbitrary caller-supplied URL (SSRF).
    #[serde(default)]
    pub descriptor: Option<crate::inference::BackendDescriptor>,
}

/// Direct 2-hop Rust↔Rust peer turn endpoint (no WebView hops).
async fn peer_turn(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<PeerTurnRequest>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !role.can_drive() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Owner Drive scope required" })),
        )
            .into_response();
    }
    let host_descriptor = state.chat.resolve_descriptor();
    let mut cfg = AgentTurnConfig::new(
        format!("peer-{}", uuid::Uuid::new_v4()),
        format!("peer-turn-{}", uuid::Uuid::new_v4()),
        host_descriptor,
    );
    cfg.max_iterations = Some(4);
    // A peer borrows this computer's model, not its files, terminal or accounts.
    cfg.profile = crate::tools::ToolModeProfile::Guest;
    let sys = body
        .system_prompt
        .unwrap_or_else(|| "You are a peer Haruspex node answering a direct request.".into());
    match state
        .core
        .run_ephemeral(
            cfg,
            sys,
            body.prompt,
            Arc::new(HeadlessInteractionDelegate),
            None,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
    {
        Ok(res) => (StatusCode::OK, Json(json!({ "answer": res.final_answer }))).into_response(),
        Err(e) => {
            redacted_error(&state.core, StatusCode::BAD_GATEWAY, &e.to_string()).into_response()
        }
    }
}

/// `/api/v1/events?page=`: the page that reads the stream.
#[derive(serde::Deserialize)]
struct EventsQuery {
    #[serde(default)]
    page: Option<String>,
}

async fn sse_events(
    State(state): State<HttpApiState>,
    Query(query): Query<EventsQuery>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    // Before the check, so no change after it is missed.
    let watch = crate::access::AccessWatch::start();
    let ip = peer_ip.map(|e| e.0 .0);
    let role = match state.auth.authenticate_request_opts(&headers, ip, false) {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    let last_id = headers
        .get("last-event-id")
        .map(|v| v.to_str().unwrap_or_default().trim().to_string());
    let page = query.page.filter(|_| role.is_owner());
    let page = page.and_then(|id| state.pages.stream(role.user_id(), &id));
    let access = StreamAccess {
        watch,
        token: crate::http_api::auth::session_cookie(&headers),
        role_now: Box::new(move || state.auth.still_allowed(&headers, ip)),
        stopping: state.stopping,
        page,
    };
    event_stream(
        state.core.events.clone(),
        &state.web_interaction,
        role,
        last_id.as_deref(),
        Some(state.core.db.clone()),
        access,
    )
    .into_response()
}

async fn redirect_app_to_root(uri: axum::http::Uri) -> impl IntoResponse {
    let target = match uri.query() {
        Some(q) if !q.is_empty() => format!("/?{q}"),
        _ => "/".to_string(),
    };
    (StatusCode::FOUND, [(axum::http::header::LOCATION, target)]).into_response()
}

async fn spa_fallback(
    State(state): State<HttpApiState>,
    uri: axum::http::Uri,
) -> impl IntoResponse {
    match &state.spa {
        Some(assets) => crate::http_api::static_spa::serve_spa_request(assets.clone(), uri)
            .await
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

/// Build the unified Axum HTTP/SSE router directly over `HttpApiState`.
pub fn build_router(state: HttpApiState) -> Router {
    Router::new()
        .route("/app", get(redirect_app_to_root))
        .route("/app/", get(redirect_app_to_root))
        .route("/api/v1/session", get(get_session))
        .route("/api/v1/auth/session", post(auth_create_session))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route(
            "/api/v1/guest/new-chat",
            post(crate::http_api::guest_routes::new_chat),
        )
        .route(
            "/api/v1/guest/name",
            post(crate::http_api::guest_routes::set_name),
        )
        .route("/api/v1/speak", post(crate::http_api::speech::speak))
        .route("/api/v1/voice", get(crate::http_api::voice::voice))
        .route("/api/v1/voice/ready", get(crate::http_api::voice::ready))
        .route("/api/v1/rpc/{cmd}", post(handle_rpc))
        .route("/api/v1/media/{kind}/{id}", get(get_media))
        .route(
            "/api/v1/upload/{kind}",
            post(crate::http_api::upload::post_upload).layer(axum::extract::DefaultBodyLimit::max(
                crate::http_api::upload::MAX_UPLOAD_BYTES,
            )),
        )
        .route("/api/v1/home", get(get_home))
        .route("/api/v1/conversations", get(list_conversations))
        .route("/api/v1/conversations/{id}", get(get_conversation))
        .route("/api/v1/chat/send", post(chat_send))
        .route("/api/v1/chat/cancel", post(chat_cancel))
        .route("/api/v1/prompts/reply", post(prompt_reply))
        .route("/api/v1/jobs", get(list_jobs))
        .route("/api/v1/jobs/{id}/run", post(run_job))
        .route("/api/v1/settings", get(get_settings))
        .route("/api/v1/peer/turn", post(peer_turn))
        .route("/api/v1/events", get(sse_events))
        .fallback(spa_fallback)
        .with_state(state)
}
