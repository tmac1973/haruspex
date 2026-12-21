//! Test connection for a Back up job's SFTP target: sign in, check the
//! folder takes a file, and show the server's host key for the job to trust
//! (`haruspex_services::backup::sftp`).

use std::path::PathBuf;

use haruspex_core::job_backup::{passphrase_key, SftpTarget};
use haruspex_services::backup::sftp::{self, Probe};

/// Connect to the SFTP server a job's settings name, whatever its host key,
/// and say what it found. The key's passphrase comes from the secret
/// `keyPassphraseRef` names, as the job reads it.
#[tauri::command]
pub async fn backup_sftp_probe(
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    key_file: String,
    key_passphrase_ref: Option<String>,
) -> Result<Probe, String> {
    let host = host.trim().to_string();
    if host.is_empty() || user.trim().is_empty() || key_file.trim().is_empty() {
        return Err("Set the Host, User and Key file first.".into());
    }
    let key_passphrase = match key_passphrase_ref.as_deref().filter(|r| !r.is_empty()) {
        None => None,
        Some(reference) => {
            let key = passphrase_key(reference).ok_or("The key passphrase setting is damaged.")?;
            Some(
                haruspex_services::secrets::get_blocking(&key)?
                    .ok_or("The key passphrase is gone. Type it again.")?,
            )
        }
    };
    let target = SftpTarget {
        host,
        port: port.unwrap_or(22),
        user: user.trim().to_string(),
        dir: path.trim().to_string(),
        key_file: PathBuf::from(key_file.trim()),
        key_passphrase,
        host_key: None,
    };
    sftp::probe(&target).await
}
