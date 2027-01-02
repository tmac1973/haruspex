//! MCP servers with no Tauri: the catalog and install manifests, server
//! settings and their OAuth sign-in, the supervisor that runs stdio and HTTP
//! servers, and the bridge that offers their tools to core. The desktop app
//! adds installs, updates and its commands on top
//! (`src-tauri/src/integrations/mcp`).

pub mod autostart;
pub mod browser_trust;
pub mod catalog;
pub mod client;
pub mod companion;
pub mod core_bridge;
pub mod http;
pub mod install;
pub mod manifest;
pub mod oauth;
pub mod own_ca;
pub mod process;
pub mod remote;
pub mod server_config;
pub mod types;
pub mod update;

pub use install::McpInstaller;
pub use process::McpSupervisor;
