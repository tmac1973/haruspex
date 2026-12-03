//! Unified Rust HTTPS/Axum API directly on `Arc<HaruspexCore>` for Owner Web UI,
//! Guest-scoped Web UI, and 2-hop Rust↔Rust peer routing.

pub mod auth;
pub mod routes;
pub mod sse;
pub mod web_interaction;

pub use auth::{AuthConfig, Role};
pub use routes::{build_router, HttpApiState, PeerTurnRequest};
pub use sse::event_visible_to_role;
pub use web_interaction::WebInteractionDelegate;
