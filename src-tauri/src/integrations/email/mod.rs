//! Multi-provider email integration: reading over IMAP, and sending over
//! SMTP — only ever a draft the user reviewed and sent from the dialog
//! (`email_compose` opens it; nothing sends on the model's say-so).
//!
//! The mail work itself (providers, accounts, IMAP, SMTP, parsing, the
//! email-request folders and the email tools' service) lives in
//! `haruspex-services` (see its `email` module) and is re-exported here.
//! What stays needs the app:
//!
//! - `commands` — `#[tauri::command]` handlers wired into `lib.rs`
//! - `parts` — the window's commands for files staged for a message
//! - `watch` — Research by email: the IDLE inbox watchers that start a job
//!   when a request arrives

pub use haruspex_services::email::*;

pub mod commands;
pub mod parts;
pub mod watch;
