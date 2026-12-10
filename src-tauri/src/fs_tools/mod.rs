//! The file tools live in `haruspex_services::fs_tools`; this adds their
//! Tauri commands, and the window's editor.

pub use haruspex_services::fs_tools::*;

pub mod absolute;
pub mod bytes;
pub mod created;
pub mod document_write;
pub mod docx;
pub mod download;
pub mod editor;
pub mod images;
pub mod odp;
pub mod path;
pub mod pdf_read;
pub mod pptx;
pub mod preview;
pub mod scratch;
pub mod text;
pub mod xlsx;
