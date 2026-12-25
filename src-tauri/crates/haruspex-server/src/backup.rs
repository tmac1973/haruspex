//! `haruspex-server backup` and `restore`, and the passphrase prompt the
//! user commands share. The archives themselves are
//! `haruspex_services::backup`, which the backup job writes too.

#[cfg(unix)]
use std::io::Write;
use std::path::Path;

pub use haruspex_services::backup::{backup, backup_encrypted, lock, restore, DataLock, DATABASE};

/// The passphrase: `--passphrase-file`, then `$HARUSPEX_BACKUP_PASSPHRASE`,
/// then a prompt when there is a terminal. `None` leaves secrets out.
pub fn passphrase(file: Option<&Path>, confirm: bool) -> Result<Option<String>, String> {
    if let Some(path) = file {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
        let p = text.trim_end_matches(['\n', '\r']).to_string();
        return Ok((!p.is_empty()).then_some(p));
    }
    if let Ok(p) = std::env::var("HARUSPEX_BACKUP_PASSPHRASE") {
        return Ok((!p.is_empty()).then_some(p));
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Ok(None);
    }
    let first = prompt_hidden("Passphrase for saved secrets (empty leaves them out): ")?;
    if first.is_empty() {
        return Ok(None);
    }
    if confirm && prompt_hidden("Again: ")? != first {
        return Err("The passphrases don't match.".into());
    }
    Ok(Some(first))
}

#[cfg(unix)]
pub(crate) fn prompt_hidden(prompt: &str) -> Result<String, String> {
    use std::os::fd::AsRawFd;
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let fd = std::io::stdin().as_raw_fd();
    // SAFETY: tcgetattr/tcsetattr on stdin with a zeroed struct they fill.
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let saved = unsafe { libc::tcgetattr(fd, &mut term) } == 0;
    let original = term;
    if saved {
        term.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &term) };
    }
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    if saved {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) };
    }
    eprintln!();
    read.map_err(|e| e.to_string())?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

#[cfg(not(unix))]
pub(crate) fn prompt_hidden(_prompt: &str) -> Result<String, String> {
    Err("Give the passphrase with --passphrase-file or HARUSPEX_BACKUP_PASSPHRASE.".into())
}
