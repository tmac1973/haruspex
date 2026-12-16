//! Starting a console program from the windowed app without a console window.
//!
//! On Windows a GUI process has no console, so every console program it starts
//! (`uv`, `python`, `wsl.exe`…) gets a new console window of its own, which
//! flashes up for as long as the program runs. `CREATE_NO_WINDOW` stops that;
//! the program's piped output is unaffected.

/// The process creation flag that starts a console program with no window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Start `cmd` with no console window on Windows; nothing elsewhere.
#[cfg(windows)]
pub fn apply(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn apply(_cmd: &mut std::process::Command) {}
