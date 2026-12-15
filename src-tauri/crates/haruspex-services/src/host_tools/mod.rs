//! The host tools core calls on that need no window: the generation and
//! video tools (`media`), the office writers (`office`), PDF pages
//! (`pdf_pages`), `check_3d` in a headless browser (`check3d`), and
//! `run_command` with its background processes (`command`, `bg_commands`).
//! The app's `host_tools` wires them onto core.

pub mod bg_commands;
pub mod bridge;
pub mod check3d;
pub mod command;
pub mod command_watch;
pub mod dav_camera;
pub mod media;
pub mod office;
pub mod pdf_pages;
pub mod progress;
pub mod schemas;
pub mod shell_interactive;
pub mod task_notices;
