//! `haruspex-server backup` and `restore`: the whole instance in one
//! `.tar.gz`, apart from what can be fetched again.
//!
//! The archive holds, in this order:
//!
//! 1. `manifest.json`: the format, the app and schema versions, and the
//!    top-level items it holds and left out.
//! 2. `secrets.enc`, when a passphrase was given: every saved secret,
//!    encrypted with a key stretched from it (PBKDF2-HMAC-SHA256,
//!    ChaCha20-Poly1305). Without one, secrets are left out and are entered
//!    again after a restore. The secrets file itself never goes in: its key
//!    sits beside it, so anyone with the archive could read it.
//! 3. `haruspex.db`: a consistent copy made with `VACUUM INTO`, so a backup
//!    can run while the server does.
//! 4. Every other top-level file and folder of the data folder, bar
//!    [`LEFT_OUT`]: anything new is kept rather than lost. In `users/`, each
//!    user's `haruspex.db` is a `VACUUM INTO` copy too, and their live
//!    database files and `notebook_work` stay out, as at the top.
//!
//! A restore needs the server stopped (it takes [`lock`]), reads the
//! manifest and the secrets before it changes anything, and moves what it
//! replaces into `restore-previous-<time>/` rather than deleting it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use haruspex_core::db::schema::SCHEMA_VERSION;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

/// The archive layout this build writes and reads.
const FORMAT: u32 = 1;

pub(crate) const MANIFEST: &str = "manifest.json";
pub(crate) const SECRETS: &str = "secrets.enc";
pub(crate) const DATABASE: &str = "haruspex.db";

/// The lock a running server holds on its data folder.
pub const LOCK_FILE: &str = "server.lock";

/// What a backup leaves out: what can be fetched or rebuilt (models, MCP
/// installs, speech voices, the engines, logs and caches), the database's
/// live files (the copy goes in instead), the secrets file and its key
/// (secrets go in encrypted, or not at all), and earlier backups.
const LEFT_OUT: &[&str] = &[
    "haruspex.db",
    "haruspex.db-wal",
    "haruspex.db-shm",
    "haruspex.db-journal",
    "models",
    "mcp",
    "tts",
    "sd-engine",
    "runtime-bin",
    "sidecars",
    "logs",
    "cache",
    "code-bg",
    "notebook_work",
    "WebKitCache",
    "localstorage",
    "localstorage-backup",
    "hsts-storage.sqlite",
    "secrets.bin",
    "secrets.key",
    "secret-keys.json",
    "backups",
    LOCK_FILE,
];

/// Left out too: anything whose name ends so (old copies, half-written files).
const LEFT_OUT_SUFFIXES: &[&str] = &[".bak", ".tmp", ".partial"];

/// PBKDF2 rounds for the passphrase. OWASP's 2023 figure for SHA-256.
const KDF_ROUNDS: u32 = 600_000;

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub app_version: String,
    pub schema_version: i64,
    pub created_at: String,
    pub with_models: bool,
    /// How many secrets `secrets.enc` holds; none when it isn't there.
    pub secrets: Option<usize>,
    /// The top-level items the archive holds, the database included.
    pub items: Vec<String>,
    /// Top-level items the data folder had that were left out.
    pub left_out: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct SealedSecrets {
    kdf: String,
    rounds: u32,
    salt: String,
    cipher: String,
    nonce: String,
    data: String,
}

pub struct BackupReport {
    pub file: PathBuf,
    pub manifest: Manifest,
    pub bytes: u64,
}

pub struct RestoreReport {
    pub manifest: Manifest,
    pub secrets: Option<usize>,
    pub previous: Option<PathBuf>,
}

/// Hold the data folder's lock, or say who has it. The server holds it for
/// as long as it runs; a restore holds it while it works.
pub fn lock(data: &Path) -> Result<File, String> {
    let path = data.join(LOCK_FILE);
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "Another haruspex-server is using {}. Stop it first.",
            data.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("Can't lock {}: {e}", path.display())),
    }
}

pub(crate) fn left_out(name: &str, with_models: bool) -> bool {
    if with_models && name == "models" {
        return false;
    }
    LEFT_OUT.contains(&name)
        || LEFT_OUT_SUFFIXES.iter().any(|s| name.ends_with(s))
        || name.starts_with("restore-previous-")
}

/// Write the whole instance to `file`. Works while the server runs.
pub fn backup(
    data: &Path,
    file: &Path,
    with_models: bool,
    passphrase: Option<&str>,
) -> Result<BackupReport, String> {
    let db_path = data.join(DATABASE);
    if !db_path.is_file() {
        return Err(format!("No database at {}", db_path.display()));
    }
    let partial = with_suffix(file, ".partial");
    let snapshot = with_suffix(file, ".db.partial");
    let result = (|| {
        let schema_version = snapshot_db(&db_path, &snapshot)?;
        let secrets = match passphrase {
            Some(p) => {
                haruspex_services::secrets::init(data.to_path_buf());
                let all = haruspex_services::secrets::export_all()?;
                Some((seal(&all, p)?, all.len()))
            }
            None => None,
        };
        let mut items = vec![DATABASE.to_string()];
        let mut left = Vec::new();
        let mut names: Vec<String> = std::fs::read_dir(data)
            .map_err(|e| format!("Can't read {}: {e}", data.display()))?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            if name == DATABASE {
                continue;
            }
            if left_out(&name, with_models) {
                left.push(name);
            } else {
                items.push(name);
            }
        }
        let manifest = Manifest {
            format: FORMAT,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version,
            created_at: chrono::Local::now().to_rfc3339(),
            with_models,
            secrets: secrets.as_ref().map(|(_, n)| *n),
            items,
            left_out: left,
        };

        let out = File::create(&partial)
            .map_err(|e| format!("Can't create {}: {e}", partial.display()))?;
        let gz = flate2::write::GzEncoder::new(out, flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        tar.follow_symlinks(false);
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        append_bytes(&mut tar, MANIFEST, &json)?;
        if let Some((sealed, _)) = &secrets {
            append_bytes(&mut tar, SECRETS, sealed)?;
        }
        tar.append_path_with_name(&snapshot, DATABASE)
            .map_err(|e| format!("Can't add the database: {e}"))?;
        for name in manifest.items.iter().skip(1) {
            let path = data.join(name);
            if name == haruspex_core::user_files::USERS_DIR && path.is_dir() {
                append_users(&mut tar, &path, &snapshot)?;
                continue;
            }
            let added = if path.is_dir() {
                tar.append_dir_all(name, &path)
            } else {
                tar.append_path_with_name(&path, name)
            };
            added.map_err(|e| format!("Can't add {}: {e}", path.display()))?;
        }
        let gz = tar
            .into_inner()
            .map_err(|e| format!("Can't finish the archive: {e}"))?;
        let out = gz
            .finish()
            .map_err(|e| format!("Can't finish the archive: {e}"))?;
        out.sync_all()
            .map_err(|e| format!("Can't write {}: {e}", partial.display()))?;
        Ok(manifest)
    })();
    let _ = std::fs::remove_file(&snapshot);
    match result {
        Ok(manifest) => {
            std::fs::rename(&partial, file)
                .map_err(|e| format!("Can't write {}: {e}", file.display()))?;
            let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
            Ok(BackupReport {
                file: file.to_path_buf(),
                manifest,
                bytes,
            })
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// `users/`: each user's folder as it is, but for their database, which goes
/// in as a consistent copy (made at `scratch`), and what a backup leaves out
/// at the top too.
fn append_users<W: Write>(
    tar: &mut tar::Builder<W>,
    users: &Path,
    scratch: &Path,
) -> Result<(), String> {
    let base = haruspex_core::user_files::USERS_DIR;
    let read = |dir: &Path| -> Result<Vec<std::fs::DirEntry>, String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("Can't read {}: {e}", dir.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        Ok(entries)
    };
    let add = |tar: &mut tar::Builder<W>, path: &Path, name: &str| {
        let added = if path.is_dir() {
            tar.append_dir_all(name, path)
        } else {
            tar.append_path_with_name(path, name)
        };
        added.map_err(|e| format!("Can't add {}: {e}", path.display()))
    };
    for user in read(users)? {
        let user_name = format!("{base}/{}", user.file_name().to_string_lossy());
        if !user.path().is_dir() {
            add(tar, &user.path(), &user_name)?;
            continue;
        }
        for item in read(&user.path())? {
            let file_name = item.file_name().to_string_lossy().into_owned();
            let name = format!("{user_name}/{file_name}");
            if file_name == DATABASE {
                snapshot_db(&item.path(), scratch)?;
                let added = tar.append_path_with_name(scratch, &name);
                let _ = std::fs::remove_file(scratch);
                added.map_err(|e| format!("Can't add {name}: {e}"))?;
            } else if !left_out(&file_name, false) {
                add(tar, &item.path(), &name)?;
            }
        }
    }
    Ok(())
}

/// Copy the live database to `dest` without changing it, and say which
/// schema it is. Refuses one a newer build wrote: its restore would be
/// refused anyway.
pub(crate) fn snapshot_db(db_path: &Path, dest: &Path) -> Result<i64, String> {
    use rusqlite::{Connection, OpenFlags};
    let _ = std::fs::remove_file(dest);
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Can't open the database: {e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| format!("Can't read the database: {e}"))?;
    if version > SCHEMA_VERSION {
        return Err(format!(
            "The database is from a newer Haruspex (schema {version}; this one knows up to \
             {SCHEMA_VERSION}). Back it up with that version."
        ));
    }
    let dest_str = dest
        .to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8", dest.display()))?;
    conn.execute("VACUUM INTO ?1", [dest_str])
        .map_err(|e| format!("Can't copy the database: {e}"))?;
    Ok(version)
}

pub(crate) fn append_bytes<W: Write>(
    tar: &mut tar::Builder<W>,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_mtime(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    );
    header.set_cksum();
    tar.append_data(&mut header, name, bytes)
        .map_err(|e| format!("Can't add {name}: {e}"))
}

pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn derive_key(passphrase: &str, salt: &[u8], rounds: u32) -> Result<LessSafeKey, String> {
    let mut key = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(rounds).ok_or("bad round count")?,
        salt,
        passphrase.as_bytes(),
        &mut key,
    );
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key).map_err(|_| "bad key")?;
    Ok(LessSafeKey::new(unbound))
}

pub(crate) fn seal(
    secrets: &BTreeMap<String, String>,
    passphrase: &str,
) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut salt).map_err(|_| "no randomness")?;
    rng.fill(&mut nonce).map_err(|_| "no randomness")?;
    let key = derive_key(passphrase, &salt, KDF_ROUNDS)?;
    let mut body = serde_json::to_vec(secrets).map_err(|e| e.to_string())?;
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut body)
        .map_err(|_| "could not encrypt the secrets")?;
    let b64 = base64::engine::general_purpose::STANDARD;
    serde_json::to_vec_pretty(&SealedSecrets {
        kdf: "pbkdf2-hmac-sha256".into(),
        rounds: KDF_ROUNDS,
        salt: b64.encode(salt),
        cipher: "chacha20-poly1305".into(),
        nonce: b64.encode(nonce),
        data: b64.encode(body),
    })
    .map_err(|e| e.to_string())
}

pub(crate) fn open_sealed(
    bytes: &[u8],
    passphrase: &str,
) -> Result<BTreeMap<String, String>, String> {
    let sealed: SealedSecrets =
        serde_json::from_slice(bytes).map_err(|e| format!("{SECRETS} is damaged: {e}"))?;
    if sealed.kdf != "pbkdf2-hmac-sha256" || sealed.cipher != "chacha20-poly1305" {
        return Err(format!("{SECRETS} uses a method this version doesn't know"));
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let damaged = |_| format!("{SECRETS} is damaged");
    let salt = b64.decode(&sealed.salt).map_err(damaged)?;
    let nonce = b64.decode(&sealed.nonce).map_err(damaged)?;
    let mut body = b64.decode(&sealed.data).map_err(damaged)?;
    let key = derive_key(passphrase, &salt, sealed.rounds)?;
    let nonce =
        Nonce::try_assume_unique_for_key(&nonce).map_err(|_| format!("{SECRETS} is damaged"))?;
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut body)
        .map_err(|_| "Wrong passphrase, or the secrets in the backup are damaged.".to_string())?;
    serde_json::from_slice(plain).map_err(|e| format!("{SECRETS} is damaged: {e}"))
}

/// Put an archive's instance back in `data`. The server must be stopped.
///
/// With a passphrase the secrets go back into this machine's store; without
/// one they are left out (and the report says so). The archive is checked
/// (manifest, schema, passphrase) before anything changes; what the archive
/// replaces is moved into `restore-previous-<time>/`. A failure partway puts
/// it back.
pub fn restore(
    data: &Path,
    file: &Path,
    passphrase: Option<&str>,
) -> Result<RestoreReport, String> {
    std::fs::create_dir_all(data).map_err(|e| format!("Can't create {}: {e}", data.display()))?;
    let _lock = lock(data)?;

    // First pass: the manifest and the secrets, before anything changes.
    let mut manifest: Option<Manifest> = None;
    let mut secrets: Option<BTreeMap<String, String>> = None;
    {
        let mut archive = open_archive(file)?;
        for entry in archive
            .entries()
            .map_err(|e| format!("Can't read {}: {e}", file.display()))?
        {
            let mut entry = entry.map_err(|e| format!("Can't read {}: {e}", file.display()))?;
            let name = entry_name(&entry)?;
            match name.as_str() {
                MANIFEST => {
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    manifest = Some(
                        serde_json::from_slice(&bytes)
                            .map_err(|e| format!("The backup's manifest is damaged: {e}"))?,
                    );
                }
                SECRETS => {
                    if let Some(p) = passphrase {
                        let mut bytes = Vec::new();
                        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                        secrets = Some(open_sealed(&bytes, p)?);
                    }
                }
                _ => break,
            }
        }
    }
    let manifest = manifest.ok_or("This isn't a haruspex-server backup (no manifest).")?;
    if manifest.format > FORMAT {
        return Err(format!(
            "This backup was made by a newer haruspex-server (format {}). Restore it with that version.",
            manifest.format
        ));
    }
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(format!(
            "This backup's database is from a newer Haruspex (schema {}; this one knows up to \
             {SCHEMA_VERSION}). Restore it with that version.",
            manifest.schema_version
        ));
    }
    let items = &manifest.items;
    for name in items {
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err(format!("The backup names an item it shouldn't: {name:?}"));
        }
    }

    // Move aside what the archive replaces.
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let previous = data.join(format!("restore-previous-{stamp}"));
    let mut moved: Vec<String> = Vec::new();
    let mut aside = |name: &str| -> Result<(), String> {
        let from = data.join(name);
        if std::fs::symlink_metadata(&from).is_err() {
            return Ok(());
        }
        std::fs::create_dir_all(&previous)
            .map_err(|e| format!("Can't create {}: {e}", previous.display()))?;
        std::fs::rename(&from, previous.join(name))
            .map_err(|e| format!("Can't move {} aside: {e}", from.display()))?;
        moved.push(name.to_string());
        Ok(())
    };
    let db_files = ["haruspex.db-wal", "haruspex.db-shm", "haruspex.db-journal"];
    let mut result: Result<(), String> = items
        .iter()
        .map(String::as_str)
        .chain(db_files)
        .try_for_each(&mut aside);

    // Second pass: unpack.
    if result.is_ok() {
        result = (|| {
            let mut archive = open_archive(file)?;
            for entry in archive.entries().map_err(|e| e.to_string())? {
                let mut entry = entry.map_err(|e| format!("Can't read {}: {e}", file.display()))?;
                let name = entry_name(&entry)?;
                if name == MANIFEST || name == SECRETS {
                    continue;
                }
                let top = name.split('/').next().unwrap_or_default();
                if !items.iter().any(|i| i == top) {
                    return Err(format!(
                        "The backup holds {name:?}, which its manifest doesn't list"
                    ));
                }
                let kind = entry.header().entry_type();
                if kind.is_symlink() || kind.is_hard_link() {
                    log::warn!("[restore] skipped link {name}");
                    continue;
                }
                entry
                    .unpack_in(data)
                    .map_err(|e| format!("Can't restore {name}: {e}"))?;
            }
            Ok(())
        })();
    }

    if let Err(e) = result {
        // Put back what was there.
        for name in items.iter().map(String::as_str).chain(db_files) {
            let path = data.join(name);
            if !moved.iter().any(|m| m == name) && !items.iter().any(|i| i == name) {
                continue;
            }
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
        for name in &moved {
            let _ = std::fs::rename(previous.join(name), data.join(name));
        }
        let _ = std::fs::remove_dir(&previous);
        return Err(format!("{e}. Nothing was changed."));
    }

    let restored_secrets = match &secrets {
        Some(s) => {
            haruspex_services::secrets::init(data.to_path_buf());
            Some(haruspex_services::secrets::import_all(s)?)
        }
        None => None,
    };
    Ok(RestoreReport {
        manifest,
        secrets: restored_secrets,
        previous: (!moved.is_empty()).then_some(previous),
    })
}

pub(crate) fn open_archive(
    file: &Path,
) -> Result<tar::Archive<flate2::read::GzDecoder<File>>, String> {
    let f = File::open(file).map_err(|e| format!("Can't open {}: {e}", file.display()))?;
    Ok(tar::Archive::new(flate2::read::GzDecoder::new(f)))
}

pub(crate) fn entry_name<R: Read>(entry: &tar::Entry<R>) -> Result<String, String> {
    let path = entry
        .path()
        .map_err(|e| format!("The backup has a bad name: {e}"))?;
    let name = path.to_string_lossy().trim_end_matches('/').to_string();
    if path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "The backup names a path outside the data folder: {name:?}"
        ));
    }
    Ok(name)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(dir: &Path) {
        let db = haruspex_core::db::InstanceDb::open(&dir.join(DATABASE)).unwrap();
        db.user().create_conversation("c1", "Kept").unwrap();
        std::fs::create_dir_all(dir.join("notebook_files/nb")).unwrap();
        std::fs::write(dir.join("notebook_files/nb/page.md"), "hello").unwrap();
        std::fs::write(dir.join("owner-clients.json"), "[]").unwrap();
        std::fs::create_dir_all(dir.join("models")).unwrap();
        std::fs::write(dir.join("models/big.gguf"), "weights").unwrap();
        std::fs::write(dir.join("old.json.bak"), "x").unwrap();
    }

    fn conversations(dir: &Path) -> Vec<String> {
        let db = haruspex_core::db::InstanceDb::open(&dir.join(DATABASE)).unwrap();
        db.user()
            .list_conversations()
            .unwrap()
            .into_iter()
            .map(|c| c.title)
            .collect()
    }

    #[test]
    fn a_backup_restores_into_an_empty_folder_without_what_can_be_fetched() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        let report = backup(src.path(), &file, false, None).unwrap();
        assert!(report
            .manifest
            .items
            .contains(&"notebook_files".to_string()));
        assert!(report.manifest.left_out.contains(&"models".to_string()));
        assert!(report
            .manifest
            .left_out
            .contains(&"old.json.bak".to_string()));
        assert_eq!(report.manifest.secrets, None);

        let dst = tempfile::tempdir().unwrap();
        let restored = restore(dst.path(), &file, None).unwrap();
        assert!(restored.previous.is_none());
        assert_eq!(conversations(dst.path()), vec!["Kept".to_string()]);
        assert_eq!(
            std::fs::read_to_string(dst.path().join("notebook_files/nb/page.md")).unwrap(),
            "hello"
        );
        assert!(!dst.path().join("models").exists());
    }

    #[test]
    fn each_users_database_goes_in_as_a_copy_without_its_live_files() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let id = "6f1c2a4e-0b7d-4c3e-9a51-2d8e7f6b1c90".to_string();
        let theirs = src.path().join("users").join(&id);
        std::fs::create_dir_all(theirs.join("notebook_work")).unwrap();
        std::fs::create_dir_all(theirs.join("images")).unwrap();
        std::fs::write(theirs.join("images/a"), "png").unwrap();
        std::fs::write(src.path().join("users/layout.json"), "{}").unwrap();
        // Held open, as the running server holds it.
        let live = haruspex_core::db::InstanceDb::open(&theirs.join(DATABASE)).unwrap();
        live.user().create_conversation("c2", "Theirs").unwrap();

        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        backup(src.path(), &file, false, None).unwrap();
        let dst = tempfile::tempdir().unwrap();
        restore(dst.path(), &file, None).unwrap();

        let restored = dst.path().join("users").join(&id);
        assert_eq!(conversations(&restored), vec!["Theirs".to_string()]);
        assert_eq!(
            std::fs::read_to_string(restored.join("images/a")).unwrap(),
            "png"
        );
        assert!(dst.path().join("users/layout.json").is_file());
        assert!(!restored.join("notebook_work").exists());
        drop(live);
    }

    #[test]
    fn with_models_takes_the_models_too() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let report = backup(src.path(), &out.path().join("m.tar.gz"), true, None).unwrap();
        assert!(report.manifest.items.contains(&"models".to_string()));
    }

    #[test]
    fn a_restore_moves_what_it_replaces_aside_and_leaves_the_rest() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        backup(src.path(), &file, false, None).unwrap();

        let dst = tempfile::tempdir().unwrap();
        let db = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        db.user().create_conversation("x", "Replaced").unwrap();
        drop(db);
        std::fs::create_dir_all(dst.path().join("models")).unwrap();
        std::fs::write(dst.path().join("models/mine.gguf"), "keep").unwrap();

        let restored = restore(dst.path(), &file, None).unwrap();
        assert_eq!(conversations(dst.path()), vec!["Kept".to_string()]);
        assert!(
            dst.path().join("models/mine.gguf").exists(),
            "not in the backup: left alone"
        );
        let previous = restored.previous.unwrap();
        assert!(previous.join(DATABASE).exists());
    }

    #[test]
    fn a_restore_refuses_while_the_server_holds_the_folder() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        backup(src.path(), &file, false, None).unwrap();
        let dst = tempfile::tempdir().unwrap();
        let _held = lock(dst.path()).unwrap();
        let err = restore(dst.path(), &file, None).err().unwrap();
        assert!(err.contains("Stop it first"), "{err}");
    }

    #[test]
    fn sealed_secrets_open_only_with_their_passphrase() {
        let mut secrets = BTreeMap::new();
        secrets.insert("apikey:k".to_string(), "sk-test".to_string());
        let sealed = seal(&secrets, "correct horse").unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("sk-test"));
        assert_eq!(open_sealed(&sealed, "correct horse").unwrap(), secrets);
        let err = open_sealed(&sealed, "wrong").err().unwrap();
        assert!(err.contains("Wrong passphrase"), "{err}");
    }

    #[test]
    fn a_wrong_passphrase_changes_nothing() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        // Build an archive with a secrets entry by hand: the store isn't
        // reachable from a test.
        let mut secrets = BTreeMap::new();
        secrets.insert("apikey:k".to_string(), "sk-test".to_string());
        {
            let f = File::create(&file).unwrap();
            let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            let manifest = Manifest {
                format: FORMAT,
                app_version: "test".into(),
                schema_version: SCHEMA_VERSION,
                created_at: String::new(),
                with_models: false,
                secrets: Some(1),
                items: vec![DATABASE.into()],
                left_out: vec![],
            };
            append_bytes(&mut tar, MANIFEST, &serde_json::to_vec(&manifest).unwrap()).unwrap();
            append_bytes(&mut tar, SECRETS, &seal(&secrets, "right").unwrap()).unwrap();
            tar.append_path_with_name(src.path().join(DATABASE), DATABASE)
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }
        let dst = tempfile::tempdir().unwrap();
        let db = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        db.user().create_conversation("x", "Mine").unwrap();
        drop(db);
        let err = restore(dst.path(), &file, Some("wrong")).err().unwrap();
        assert!(err.contains("Wrong passphrase"), "{err}");
        assert_eq!(conversations(dst.path()), vec!["Mine".to_string()]);
        assert!(!std::fs::read_dir(dst.path()).unwrap().flatten().any(|e| e
            .file_name()
            .to_string_lossy()
            .starts_with("restore-previous-")));
    }

    #[test]
    fn a_backup_from_a_newer_format_is_refused() {
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        {
            let f = File::create(&file).unwrap();
            let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            let manifest = serde_json::json!({
                "format": FORMAT + 1, "app_version": "9", "schema_version": 1,
                "created_at": "", "with_models": false, "secrets": null,
                "items": [], "left_out": []
            });
            append_bytes(&mut tar, MANIFEST, manifest.to_string().as_bytes()).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }
        let dst = tempfile::tempdir().unwrap();
        let err = restore(dst.path(), &file, None).err().unwrap();
        assert!(err.contains("newer haruspex-server"), "{err}");
    }
}
