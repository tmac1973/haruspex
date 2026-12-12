//! A Code session's pull request: the client, rules, Auto-fix and the
//! watcher are `haruspex_services::code::github_pr`. Here are the window's
//! commands and the watcher's events to the window.

pub use haruspex_services::code::github_pr::*;

pub mod commands;
pub mod watch;
