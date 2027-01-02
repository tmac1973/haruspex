//! Unified Rust HTTPS/Axum API directly on `Arc<HaruspexCore>` for Owner Web UI,
//! Guest-scoped Web UI, and 2-hop Rust↔Rust peer routing.

pub mod audit;
pub mod auth;
pub mod guest_routes;
pub mod guests;
pub mod host_rpc;
pub mod media;
pub mod pages;
pub mod routes;
pub mod rpc_code;
pub mod rpc_dispatch;
pub mod rpc_jobs;
pub mod rpc_notebooks;
pub mod rpc_shell;
pub(crate) mod rpc_util;
pub mod speech;
pub mod sse;
pub mod static_spa;
pub mod upload;
pub mod voice;
pub mod web_interaction;

pub use audit::{AuditEvent, AuditSink};
pub use auth::{
    build_clear_session_cookie, build_login_cookie, build_session_cookie, cross_site,
    session_cookie, AuthConfig, OwnerScopes, PasswordLogin, PeerIp, PeerTrustChecker, Role,
    TokenRedeemer, TokenValidator, CSRF_HEADER, LOGIN_LIFETIME_SECS,
};
pub use guests::{GuestInfo, GuestRefusal, GuestTrust, Guests, GUEST_TOOLS};
pub use host_rpc::{FolderArg, HostRpc, HostRpcAccess, HostRpcCaller, HostRpcFuture, NoHostRpc};
pub use media::{EmptyMediaResolver, MediaResolver};
pub use pages::{PageStream, Pages};
pub use routes::{build_router, HttpApiState, PeerTurnRequest};
pub use rpc_shell::{ShellPtyBridge, TerminalCaller, TerminalKind};
pub use speech::{NoSpeech, Speech, SpeechFuture};
pub use sse::event_visible_to;
pub use static_spa::{SpaAssets, SpaDir};
pub use upload::{NoUploads, UploadResolver, MAX_UPLOAD_BYTES};
pub use voice::{
    FromPage, NoVoice, ToPage, VoiceCaller, VoiceChannels, VoiceClose, VoiceFuture, VoiceHost,
    VoiceOrder,
};
pub use web_interaction::WebInteractionDelegate;
