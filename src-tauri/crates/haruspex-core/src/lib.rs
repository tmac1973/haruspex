//! Tauri-free core library for Haruspex.
//!
//! Contains the pure Rust persistence layer (`db`), GGUF header reader
//! (`gguf`), model-fit host memory helpers (`model_fit`), LAN/token auth
//! helpers (`net_auth`), and leaf utilities (`time_util`, `sync_util`,
//! `hash_util`, `text_util`, `file_util`). Must never depend on `tauri` or
//! any `tauri-plugin-*` crate.

pub mod access;
pub mod agent;
pub mod camera;
pub mod chat;
pub mod code;
pub mod code_writes;
pub mod core;
pub mod db;
pub mod delegate_holds;
pub mod events;
pub mod file_util;
pub mod generation_spend;
pub mod gguf;
pub mod guide;
pub mod hash_util;
pub mod host_util;
pub mod http_api;
pub mod image_ops;
pub mod inference;
pub mod inference_queue;
pub mod job_backup;
pub mod job_images;
pub mod job_media;
pub mod job_model3d;
pub mod job_video;
pub mod job_worktree;
pub mod jobs;
pub mod keep_awake;
pub mod memory_embedder;
pub mod memory_pipeline;
pub mod model_fit;
pub mod model_judge;
pub mod model_rules;
pub mod models;
pub mod net_auth;
pub mod no_window;
pub mod notebook_files;
pub mod notice_turn;
pub mod notify;
pub mod path_util;
pub mod prompts;
pub mod python_lint;
pub mod rpc_args;
pub mod scope;
pub mod secrets;
pub mod services;
pub mod settings;
pub mod shell;
pub mod skills;
pub mod subtask_worktree;
pub mod sync_util;
pub mod text_edit;
pub mod text_util;
pub mod time_util;
pub mod tools;
pub mod user_files;
pub mod workspaces;
pub mod wsl_path;

pub use core::{same_for_all, HaruspexCore, HaruspexCoreConfig, HostFor};

#[cfg(test)]
mod test_util;
