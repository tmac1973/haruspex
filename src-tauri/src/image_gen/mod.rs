//! The image pipeline's Tauri commands. The pipeline itself (normalize,
//! palette, sheets, textures and the rest) is `haruspex_core::image_ops`, so
//! a job in core runs the same code the window does.

pub mod commands;
