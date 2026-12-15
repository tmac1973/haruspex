//! Guest chat: people the owner shares one link with, each in a chat of their
//! own with web tools only.
//!
//! It is served by the one HTTPS server Remote control uses too, on its port
//! (`owner::commands::reconcile`), and core does the work: admitting guests,
//! their cookies, chats, limits and turns (`haruspex_core::http_api::guests`),
//! and the page (the SPA's guest shell). What Settings → Guest chat asks for
//! and is shown, and the link's QR code, are in services
//! (`haruspex_services::owner::guest`), which `haruspex-server` uses too.
//! What stays here is the window's side: its [`commands`], and what guests
//! do, for the owner's panel and sidebar ([`activity`]).

pub mod activity;
pub mod commands;
pub mod link;

pub use commands::*;
