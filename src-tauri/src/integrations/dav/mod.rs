//! CalDAV and CardDAV live in `haruspex_services::dav`; this adds their
//! Tauri commands.

pub use haruspex_services::dav::*;

pub mod commands;
pub mod contact_book;
pub mod google;
