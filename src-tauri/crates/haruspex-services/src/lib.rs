//! Services the desktop app and a server binary share, with no Tauri in
//! them. `haruspex-core` holds the agent, the database and the HTTP API and
//! reaches the operating system through traits; this crate holds what
//! implements them there, with plain constructors, so a process with no
//! window can build the same core the desktop app builds.

pub use haruspex_core::{file_util, sync_util};

pub mod secrets;

#[cfg(test)]
mod test_util;
