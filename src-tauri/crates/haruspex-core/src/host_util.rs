//! This computer's name, for text that tells the user which computer did
//! something: the Remote control page's notice, and a GitHub request's
//! "picked up on" comment. And the user's home folder.

/// The user's home folder from the environment: `%USERPROFILE%` on Windows,
/// `$HOME` elsewhere. For code with no `AppHandle` to ask Tauri.
pub fn home_dir() -> Option<std::path::PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
}

/// The computer's host name. Best effort by design: the fallback still says
/// something true.
pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "this computer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_name_is_never_empty() {
        let name = host_name();
        assert!(!name.trim().is_empty());
        assert_eq!(name, name.trim());
    }
}
