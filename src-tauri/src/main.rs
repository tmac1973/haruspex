// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Started by the app itself to run one sandboxed command: nothing else
    // may start first (a new user namespace needs a single thread; on
    // Windows it starts Python in its AppContainer).
    app_lib::command_sandbox_helper_if_asked();

    // `npm run tauri dev` leaves Haruspex's node_modules/.bin on PATH and
    // its npm config in the environment; no command the app runs gets them.
    // Still on one thread, as `set_var` needs.
    haruspex_services::env_util::drop_npm_launch_env();

    // Work around WebKitGTK DMA-BUF rendering bugs (blank/corrupted window)
    // on certain GPU/driver combinations. Safe to set unconditionally on Linux.
    #[cfg(target_os = "linux")]
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        // Without that renderer WebKit may draw on the wrong GPU of two.
        haruspex_services::webkit_gpu::use_display_gpu();
    }

    app_lib::run();
}
