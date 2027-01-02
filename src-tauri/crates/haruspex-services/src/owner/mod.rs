//! The owner API's server: the HTTPS listener, its certificate, the paired
//! devices and their tokens, pairing codes, and who may connect without a
//! token. The desktop app wires it to its caches and its window
//! (`src-tauri/src/owner/`); a server binary can wire the same pieces.

#[cfg(test)]
mod access_tests;
pub mod api;
pub mod audit;
pub mod clients;
pub mod forwarded;
pub mod guest;
pub mod host_rpc;
pub mod identity;
pub mod integrations_rpc;
pub mod mcp_rpc;
pub mod media;
pub mod metrics;
pub mod pairing;
pub mod project_files;
pub mod server;
pub mod skills_rpc;
pub mod speech;
pub mod staging;
pub mod tls;
pub mod tls_listen;
pub mod trust;
pub mod users;
pub mod voice;
