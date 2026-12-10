//! The host tools core calls on that need no window: the generation and
//! video tools (`media`), the office writers (`office`), PDF pages
//! (`pdf_pages`) and `check_3d` in a headless browser (`check3d`). The app's
//! `host_tools` wires them onto core.

pub mod check3d;
pub mod media;
pub mod office;
pub mod pdf_pages;
