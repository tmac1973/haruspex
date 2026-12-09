//! Services the desktop app and a server binary share, with no Tauri in
//! them. `haruspex-core` holds the agent, the database and the HTTP API and
//! reaches the operating system through traits; this crate holds what
//! implements them there, with plain constructors, so a process with no
//! window can build the same core the desktop app builds.

pub use haruspex_core::{db, file_util, model_fit, sync_util, text_util, time_util};

pub mod command_scope;
pub mod email;
pub mod env_util;
pub mod links;
pub mod loopback;
pub mod mcp;
pub mod media_env;
pub mod net_util;
pub mod orphans;
pub mod process_util;
pub mod proxy;
pub mod runtimes;
pub mod secrets;
pub mod shell;
pub mod sidecar_util;

#[cfg(test)]
mod test_util;
