// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Started by the app itself to run one sandboxed command: nothing else
    // may start first (a new user namespace needs a single thread; on
    // Windows it starts Python in its AppContainer).
    #[cfg(any(target_os = "linux", windows))]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(app_lib::COMMAND_SANDBOX_FLAG))
    {
        app_lib::command_sandbox_helper();
    }

    // Work around WebKitGTK DMA-BUF rendering bugs (blank/corrupted window)
    // on certain GPU/driver combinations. Safe to set unconditionally on Linux.
    #[cfg(target_os = "linux")]
    std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");

    app_lib::run();
}
