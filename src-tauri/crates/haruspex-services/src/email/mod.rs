//! Email over IMAP and SMTP, with no Tauri: accounts and their secrets,
//! listing and reading, sending and replying, the email-request folders, and
//! files staged for a message. The desktop app adds its commands and the
//! inbox watcher on top (`src-tauri/src/integrations/email`).
//!
//! - `provider` — built-in provider presets (Gmail, Fastmail, iCloud, …)
//! - `auth` — `EmailAccount` credential struct + validation
//! - `parser` — `NormalizedMessage` + `EmailListing` types and the
//!   RFC 5322 → normalized conversion via `mail-parser`
//! - `imap_client` — async-imap + tokio-rustls wrapper; connect,
//!   SEARCH, FETCH, BODY.PEEK, the kept session, saving to Sent
//! - `structure` — BODYSTRUCTURE → the text part a preview reads
//! - `text` — HTML to text and quote stripping
//! - `reader` — a message with its HTML part, for Home's email reader
//! - `smtp_client` — lettre sending, and the reply a draft starts from
//! - `requests` — Research by email: request scan, the Sent-copy check,
//!   reply lookup and the job's folders
//! - `request_reply` — Research by email: the threaded reply to a request
//! - `auth_results` — Authentication-Results → DKIM, SPF, DMARC
//! - `sub_agent` — email_summarize_message implementation (focused
//!   chat completion that compresses one message body)
//! - `parts` — files staged for a message being written
//! - `commands` — what the email commands do, for the window and a browser
//! - `service` — core's `EmailService` over all of the above

pub mod auth;
pub mod auth_results;
pub mod body;
pub mod commands;
pub mod imap_client;
pub mod notices;
pub mod parser;
pub mod parts;
pub mod pictures;
pub mod provider;
pub mod reader;
pub mod request_reply;
pub mod requests;
pub mod service;
pub mod smtp_client;
pub mod structure;
pub mod sub_agent;
pub mod text;
pub mod watch;
