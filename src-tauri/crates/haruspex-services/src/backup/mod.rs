//! The whole instance in one `.tar.gz`, apart from what can be fetched
//! again: `haruspex-server backup` and `restore`, and the backup job
//! ([`job`]). One user's data is [`user`].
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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use base64::Engine as _;
use haruspex_core::db::schema::SCHEMA_VERSION;
use haruspex_core::job_backup::OwnRun;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

pub mod crypt;
pub mod drive;
mod interrupted;
pub mod job;
pub mod s3;
pub mod sftp;
pub mod staged;
mod tree;
pub mod user;

use interrupted::Running;

/// The archive layout this build writes and reads.
const FORMAT: u32 = 1;

pub const MANIFEST: &str = "manifest.json";
pub const SECRETS: &str = "secrets.enc";
pub const DATABASE: &str = "haruspex.db";

/// The lock a running server holds on its data folder.
pub const LOCK_FILE: &str = "server.lock";

/// What a backup leaves out: what can be fetched or rebuilt (models, MCP
/// installs, speech voices, the engines, logs and caches), the database's
/// live files (the copy goes in instead), the secrets file and its key
/// (secrets go in encrypted, or not at all), the projects' git tokens for
/// App Toolchest (`app_toolchest::credentials`; a restored project connects
/// again), earlier backups, a staged restore ([`staged`]), and the desktop webview's own storage, which it holds
/// open while the app runs.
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
    "app-toolchest",
    "backups",
    "storage",
    "CacheStorage",
    "mediakeys",
    "EBWebView",
    staged::PENDING,
    staged::OUTCOME,
    staged::DOWNLOADS,
    interrupted::RUNNING,
    LOCK_FILE,
];

/// Left out too: anything whose name ends so (old copies, half-written files).
const LEFT_OUT_SUFFIXES: &[&str] = &[".bak", ".tmp", ".partial"];

/// PBKDF2 rounds for the passphrase. OWASP's 2023 figure for SHA-256.
pub(crate) const KDF_ROUNDS: u32 = 600_000;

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

/// The data folder's lock, held until this is dropped.
///
/// Dropping it unlocks the file rather than only closing it. A program being
/// started has a copy of every open file until it runs, and on Linux and
/// macOS a lock lasts until the last copy closes: closing ours could leave
/// the folder locked with nobody using it.
#[derive(Debug)]
#[must_use = "the data folder is unlocked when this is dropped"]
pub struct DataLock(File);

impl Drop for DataLock {
    fn drop(&mut self) {
        if let Err(e) = self.0.unlock() {
            log::warn!("[backup] can't unlock the data folder: {e}");
        }
    }
}

/// Hold the data folder's lock, or say who has it. The server holds it for
/// as long as it runs; a restore holds it while it works. A restore that was
/// stopped in the middle is undone first.
pub fn lock(data: &Path) -> Result<DataLock, String> {
    let held = try_lock(data)?;
    interrupted::undo(data);
    Ok(held)
}

fn try_lock(data: &Path) -> Result<DataLock, String> {
    let path = data.join(LOCK_FILE);
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(DataLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "Another haruspex-server is using {}. Stop it first.",
            data.display()
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("Can't lock {}: {e}", path.display())),
    }
}

pub fn left_out(name: &str, with_models: bool) -> bool {
    if with_models && name == "models" {
        return false;
    }
    LEFT_OUT.contains(&name)
        || LEFT_OUT_SUFFIXES.iter().any(|s| name.ends_with(s))
        || name.starts_with("restore-previous-")
}

/// Stops a backup that is being written: the archive's output fails its next
/// write once the flag is set, so a backup stops even inside a large file,
/// and the partial file is removed. [`Stop::never`] for one nothing stops.
#[derive(Clone, Debug, Default)]
pub struct Stop(Option<Arc<AtomicBool>>);

/// The error a stopped backup returns.
pub const STOPPED: &str = "The backup was stopped.";

impl Stop {
    pub fn never() -> Self {
        Self(None)
    }

    /// Stops when `flag` is set.
    pub fn on(flag: Arc<AtomicBool>) -> Self {
        Self(Some(flag))
    }

    pub fn stopped(&self) -> bool {
        self.0.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
    }

    fn check(&self) -> Result<(), String> {
        if self.stopped() {
            Err(STOPPED.into())
        } else {
            Ok(())
        }
    }

    /// `out`, failing every write once this has stopped.
    pub(crate) fn guard<W: Write>(&self, out: W) -> Stoppable<W> {
        Stoppable {
            inner: out,
            stop: self.clone(),
        }
    }

    /// A stopped backup's error in its own words, whatever step it hit.
    pub(crate) fn explain(&self, err: String) -> String {
        if self.stopped() {
            STOPPED.into()
        } else {
            err
        }
    }
}

/// A writer that fails once its [`Stop`] has stopped.
pub(crate) struct Stoppable<W> {
    inner: W,
    stop: Stop,
}

impl<W> Stoppable<W> {
    pub(crate) fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> Write for Stoppable<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.stop.stopped() {
            return Err(std::io::Error::other(STOPPED));
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// How much of a backup's start a remote target reads for its manifest, the
/// archive's first entry.
pub(crate) const MANIFEST_READ: usize = 256 * 1024;

/// Where an archive goes as it is written: a file here ([`FileSink`]), or
/// one on another machine ([`sftp`], [`s3`]). Dropping one that wasn't committed
/// takes away what it wrote, so a failed or stopped backup leaves nothing.
pub trait Sink: Write + Send {
    /// Everything is written: make the archive whole where it goes, under
    /// its own name. Its size.
    fn commit(self: Box<Self>) -> Result<u64, String>;
}

/// An archive written to `<file>.partial`, renamed to `file` when it is
/// committed.
pub struct FileSink {
    out: Option<File>,
    partial: PathBuf,
    file: PathBuf,
}

impl FileSink {
    pub fn create(file: &Path) -> Result<Self, String> {
        let partial = with_suffix(file, ".partial");
        let out = File::create(&partial)
            .map_err(|e| format!("Can't create {}: {e}", partial.display()))?;
        Ok(Self {
            out: Some(out),
            partial,
            file: file.to_path_buf(),
        })
    }

    fn out(&mut self) -> std::io::Result<&mut File> {
        self.out
            .as_mut()
            .ok_or_else(|| std::io::Error::other("The backup file is closed."))
    }
}

impl Write for FileSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out()?.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out()?.flush()
    }
}

impl Sink for FileSink {
    fn commit(mut self: Box<Self>) -> Result<u64, String> {
        let out = self.out.take().ok_or("The backup file is closed.")?;
        out.sync_all()
            .map_err(|e| format!("Can't write {}: {e}", self.partial.display()))?;
        drop(out);
        std::fs::rename(&self.partial, &self.file)
            .map_err(|e| format!("Can't write {}: {e}", self.file.display()))?;
        Ok(std::fs::metadata(&self.file).map(|m| m.len()).unwrap_or(0))
    }
}

impl Drop for FileSink {
    fn drop(&mut self) {
        if self.out.take().is_some() {
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

/// Write the whole instance to `file`. Works while the server runs.
pub fn backup(
    data: &Path,
    file: &Path,
    with_models: bool,
    passphrase: Option<&str>,
) -> Result<BackupReport, String> {
    backup_until(data, file, with_models, passphrase, &Stop::never())
}

/// [`backup`] with the whole archive encrypted with `passphrase` too
/// ([`crypt`]), which seals the saved secrets in as well.
pub fn backup_encrypted(
    data: &Path,
    file: &Path,
    with_models: bool,
    passphrase: &str,
) -> Result<BackupReport, String> {
    let sink = Box::new(crypt::EncryptSink::new(
        Box::new(FileSink::create(file)?),
        passphrase,
    )?);
    // Not beside the archive: it isn't encrypted.
    let scratch = scratch_in(data);
    let (manifest, bytes) = backup_into(
        data,
        sink,
        &scratch,
        with_models,
        Some(passphrase),
        None,
        &Stop::never(),
    )?;
    Ok(BackupReport {
        file: file.to_path_buf(),
        manifest,
        bytes,
    })
}

/// [`backup`], ending early once `stop` stops.
pub fn backup_until(
    data: &Path,
    file: &Path,
    with_models: bool,
    passphrase: Option<&str>,
    stop: &Stop,
) -> Result<BackupReport, String> {
    let sink = Box::new(FileSink::create(file)?);
    let scratch = with_suffix(file, ".db.partial");
    let (manifest, bytes) = backup_into(data, sink, &scratch, with_models, passphrase, None, stop)?;
    Ok(BackupReport {
        file: file.to_path_buf(),
        manifest,
        bytes,
    })
}

/// Where in the data folder a backup makes the database's copy, under a name
/// no other backup is using and that a backup leaves out.
pub(crate) fn scratch_in(data: &Path) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    data.join(format!(
        "backup-{}-{}.db.partial",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The whole instance written into `sink`, committed when it is whole. The
/// database's copy is made at `scratch` on the way and removed. Its manifest
/// and size.
pub fn backup_into(
    data: &Path,
    sink: Box<dyn Sink>,
    scratch: &Path,
    with_models: bool,
    passphrase: Option<&str>,
    own_run: Option<&OwnRun>,
    stop: &Stop,
) -> Result<(Manifest, u64), String> {
    let db_path = data.join(DATABASE);
    if !db_path.is_file() {
        return Err(format!("No database at {}", db_path.display()));
    }
    let result = (|| {
        stop.check()?;
        let instance_run = own_run.filter(|r| r.owner.is_none()).map(|r| r.run_id);
        let schema_version = snapshot_db(&db_path, scratch, instance_run)?;
        stop.check()?;
        let secrets = match passphrase {
            Some(p) => {
                crate::secrets::init(data.to_path_buf());
                let all = crate::secrets::export_all()?;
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

        let gz = flate2::write::GzEncoder::new(stop.guard(sink), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        tar.follow_symlinks(false);
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        append_bytes(&mut tar, MANIFEST, &json)?;
        if let Some((sealed, _)) = &secrets {
            append_bytes(&mut tar, SECRETS, sealed)?;
        }
        tar.append_path_with_name(scratch, DATABASE)
            .map_err(|e| format!("Can't add the database: {e}"))?;
        for name in manifest.items.iter().skip(1) {
            let path = data.join(name);
            if name == haruspex_core::user_files::USERS_DIR && path.is_dir() {
                let user_run = own_run.and_then(|r| Some((r.owner.as_deref()?, r.run_id)));
                append_users(&mut tar, &path, scratch, user_run)?;
                continue;
            }
            tree::append(&mut tar, name, &path)?;
        }
        let sink = finish(tar)?;
        stop.check()?;
        let bytes = sink.commit()?;
        Ok((manifest, bytes))
    })()
    .map_err(|e| stop.explain(e));
    let _ = std::fs::remove_file(scratch);
    result
}

/// The archive's last bytes written, and its sink back to commit.
pub(crate) fn finish(
    tar: tar::Builder<flate2::write::GzEncoder<Stoppable<Box<dyn Sink>>>>,
) -> Result<Box<dyn Sink>, String> {
    let mut sink = tar
        .into_inner()
        .and_then(|gz| gz.finish())
        .map_err(|e| format!("Can't finish the archive: {e}"))?
        .into_inner();
    sink.flush()
        .map_err(|e| format!("Can't finish the archive: {e}"))?;
    Ok(sink)
}

/// `users/`: each user's folder as it is, but for their database, which goes
/// in as a consistent copy (made at `scratch`), and what a backup leaves out
/// at the top too. `own_run` is the run making the backup, by its owner.
fn append_users<W: Write>(
    tar: &mut tar::Builder<W>,
    users: &Path,
    scratch: &Path,
    own_run: Option<(&str, i64)>,
) -> Result<(), String> {
    let base = haruspex_core::user_files::USERS_DIR;
    let read = |dir: &Path| -> Result<Vec<std::fs::DirEntry>, String> {
        let mut entries: Vec<_> = match std::fs::read_dir(dir) {
            Ok(entries) => entries.flatten().collect(),
            // Removed since their folder was listed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("Can't read {}: {e}", dir.display())),
        };
        entries.sort_by_key(|e| e.file_name());
        Ok(entries)
    };
    for user in read(users)? {
        let user_name = format!("{base}/{}", user.file_name().to_string_lossy());
        if !user.path().is_dir() {
            tree::append(tar, &user_name, &user.path())?;
            continue;
        }
        for item in read(&user.path())? {
            let file_name = item.file_name().to_string_lossy().into_owned();
            let name = format!("{user_name}/{file_name}");
            if file_name == DATABASE {
                let theirs = own_run
                    .filter(|(owner, _)| *owner == user.file_name().to_string_lossy())
                    .map(|(_, run)| run);
                snapshot_db(&item.path(), scratch, theirs)?;
                let added = tar.append_path_with_name(scratch, &name);
                let _ = std::fs::remove_file(scratch);
                added.map_err(|e| format!("Can't add {name}: {e}"))?;
            } else if !left_out(&file_name, false) {
                tree::append(tar, &name, &item.path())?;
            }
        }
    }
    Ok(())
}

/// Copy the live database to `dest` without changing it, and say which
/// schema it is. Refuses one a newer build wrote: its restore would be
/// refused anyway. `own_run`, the run making the backup when this database
/// holds it, is marked finished in the copy.
pub fn snapshot_db(db_path: &Path, dest: &Path, own_run: Option<i64>) -> Result<i64, String> {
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
    if let Some(run_id) = own_run {
        let copy = Connection::open(dest).map_err(|e| format!("Can't open the copy: {e}"))?;
        haruspex_core::db::settle_copied_run(&copy, run_id)?;
    }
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
    header.set_mtime(haruspex_core::time_util::now_secs_u64());
    header.set_cksum();
    tar.append_data(&mut header, name, bytes)
        .map_err(|e| format!("Can't add {name}: {e}"))
}

pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub(crate) fn derive_key(
    passphrase: &str,
    salt: &[u8],
    rounds: u32,
) -> Result<LessSafeKey, String> {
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

/// Whether this build can restore what `manifest` describes: a format and a
/// database it knows, and top-level names only.
fn check_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.format > FORMAT {
        return Err(format!(
            "This backup was made by a newer Haruspex (format {}). Restore it with that version.",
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
    for name in &manifest.items {
        if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err(format!("The backup names an item it shouldn't: {name:?}"));
        }
    }
    Ok(())
}

/// The manifest of the whole-instance backup in `file`, checked as a
/// restore would check it. Reads only the start of the archive.
/// An encrypted one needs `passphrase`.
pub fn read_manifest(file: &Path, passphrase: Option<&str>) -> Result<Manifest, String> {
    let f = File::open(file).map_err(|e| format!("Can't open {}: {e}", file.display()))?;
    read_manifest_from(f, file, passphrase)
}

/// [`read_manifest`] for a backup read from `reader`: its start is enough.
/// `file` names it in the errors.
pub fn read_manifest_from<R: Read + Send + 'static>(
    reader: R,
    file: &Path,
    passphrase: Option<&str>,
) -> Result<Manifest, String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(plain(reader, passphrase)?));
    let entries = archive
        .entries()
        .map_err(|e| format!("Can't read {}: {e}", file.display()))?;
    if let Some(entry) = entries.into_iter().next() {
        let mut entry = entry.map_err(|_| not_a_backup(file))?;
        if entry_name(&entry)? == MANIFEST {
            let mut bytes = Vec::new();
            entry
                .read_to_end(&mut bytes)
                .map_err(|_| not_a_backup(file))?;
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|e| format!("The backup's manifest is damaged: {e}"))?;
            if value.get("kind").and_then(serde_json::Value::as_str) == Some(user::KIND) {
                return Err(
                    "This is one person's data from a server, not a whole backup. \
                            Import it there with haruspex-server import-user."
                        .into(),
                );
            }
            let manifest: Manifest = serde_json::from_value(value)
                .map_err(|e| format!("The backup's manifest is damaged: {e}"))?;
            check_manifest(&manifest)?;
            return Ok(manifest);
        }
    }
    Err(not_a_backup(file))
}

/// The saved secrets sealed in the backup in `file`, opened with
/// `passphrase`: checks the passphrase before a restore is staged. An empty
/// map when the backup holds none.
pub fn read_secrets(file: &Path, passphrase: &str) -> Result<BTreeMap<String, String>, String> {
    let mut archive = open_archive(file, Some(passphrase))?;
    for entry in archive
        .entries()
        .map_err(|e| format!("Can't read {}: {e}", file.display()))?
    {
        let mut entry = entry.map_err(|_| not_a_backup(file))?;
        match entry_name(&entry)?.as_str() {
            MANIFEST => {}
            SECRETS => {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                return open_sealed(&bytes, passphrase);
            }
            _ => break,
        }
    }
    Ok(BTreeMap::new())
}

fn not_a_backup(file: &Path) -> String {
    format!("{} isn't a Haruspex backup.", file.display())
}

/// Put an archive's instance back in `data`. The server must be stopped.
///
/// With a passphrase the secrets go back into this machine's store; without
/// one they are left out (and the report says so). The archive is checked
/// (manifest, schema, passphrase) before anything changes; what the archive
/// replaces is moved into `restore-previous-<time>/`. A failure partway puts
/// it back, and so does the next [`lock`] when the computer stops partway.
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
        let mut archive = open_archive(file, passphrase)?;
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
    let manifest = manifest.ok_or("This isn't a Haruspex backup (no manifest).")?;
    check_manifest(&manifest)?;
    // An older backup may hold what this build leaves out (the webview's
    // storage, held open while the app runs): it stays as it is here.
    let skipped: Vec<String> = manifest
        .items
        .iter()
        .filter(|name| *name != DATABASE && left_out(name, manifest.with_models))
        .cloned()
        .collect();
    let items: &Vec<String> = &manifest
        .items
        .iter()
        .filter(|name| !skipped.contains(name))
        .cloned()
        .collect();

    // Move aside what the archive replaces.
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut name = format!("restore-previous-{stamp}");
    // Its own folder: a failure brings back everything in it.
    while std::fs::symlink_metadata(data.join(&name)).is_ok() {
        name.push_str("-2");
    }
    let mut running = Running {
        file: file.to_path_buf(),
        previous: name,
        items: items.clone(),
        unpacking: false,
    };
    let previous = data.join(&running.previous);
    running
        .save(data)
        .map_err(|e| format!("{e}. Nothing was changed."))?;
    let mut moved = false;
    let mut aside = |name: &str| -> Result<(), String> {
        let from = data.join(name);
        match std::fs::symlink_metadata(&from) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Can't read {}: {e}", from.display())),
        }
        std::fs::create_dir_all(&previous)
            .map_err(|e| format!("Can't create {}: {e}", previous.display()))?;
        std::fs::rename(&from, previous.join(name))
            .map_err(|e| format!("Can't move {} aside: {e}", from.display()))?;
        moved = true;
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
        running.unpacking = true;
        result = running.save(data);
        running.unpacking = result.is_ok();
    }
    if running.unpacking {
        result = (|| {
            let mut archive = open_archive(file, passphrase)?;
            for entry in archive.entries().map_err(|e| e.to_string())? {
                let mut entry = entry.map_err(|e| format!("Can't read {}: {e}", file.display()))?;
                let name = entry_name(&entry)?;
                if name == MANIFEST || name == SECRETS {
                    continue;
                }
                let top = name.split('/').next().unwrap_or_default();
                if skipped.iter().any(|i| i == top) {
                    continue;
                }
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

    // The secrets, while the data can still be put back. Then the note goes:
    // left there, the next start would undo this restore.
    let mut restored_secrets = None;
    let result = result
        .and_then(|()| {
            if let Some(s) = &secrets {
                crate::secrets::init(data.to_path_buf());
                restored_secrets = Some(crate::secrets::import_all(s)?);
            }
            Ok(())
        })
        .and_then(|()| Running::done(data));

    if let Err(e) = result {
        let stuck = running.undo(data);
        if !stuck.is_empty() {
            return Err(format!("{e}. {}", not_put_back(&stuck, &previous)));
        }
        return Err(format!("{e}. Nothing was changed."));
    }
    Ok(RestoreReport {
        manifest,
        secrets: restored_secrets,
        previous: moved.then_some(previous),
    })
}

/// Which of what a restore moved aside couldn't be put back, and where it is.
fn not_put_back(stuck: &[String], previous: &Path) -> String {
    format!(
        "Not everything could be put back: {} from before the restore is in {}.",
        stuck.join(", "),
        previous.display()
    )
}

/// A backup's `.tar.gz`, as it is read.
pub(crate) type Archive = tar::Archive<flate2::read::GzDecoder<Box<dyn Read + Send>>>;

/// The archive in `file`, decrypted as it is read when it is encrypted
/// (with `passphrase`, which it then needs).
pub(crate) fn open_archive(file: &Path, passphrase: Option<&str>) -> Result<Archive, String> {
    let f = File::open(file).map_err(|e| format!("Can't open {}: {e}", file.display()))?;
    let reader = plain(std::io::BufReader::new(f), passphrase)?;
    Ok(tar::Archive::new(flate2::read::GzDecoder::new(reader)))
}

/// What a backup needs when it is encrypted and no passphrase came.
pub const NEEDS_PASSPHRASE: &str = "This backup is encrypted. Give its passphrase to read it.";

/// `reader` as the plain `.tar.gz` it holds: decrypted with `passphrase`
/// when it is an encrypted backup ([`crypt`]), as it is.
pub(crate) fn plain<R: Read + Send + 'static>(
    mut reader: R,
    passphrase: Option<&str>,
) -> Result<Box<dyn Read + Send>, String> {
    let mut head = vec![0u8; crypt::MAGIC.len()];
    let got =
        crypt::fill(&mut reader, &mut head).map_err(|e| format!("Can't read the backup: {e}"))?;
    head.truncate(got);
    let encrypted = crypt::starts_encrypted(&head);
    let whole = std::io::Cursor::new(head).chain(reader);
    if !encrypted {
        return Ok(Box::new(whole));
    }
    let passphrase = passphrase
        .filter(|p| !p.is_empty())
        .ok_or(NEEDS_PASSPHRASE)?;
    Ok(Box::new(crypt::DecryptReader::new(whole, passphrase)?))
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

    /// A job in the database at `dir`, with a run that has started.
    fn running_run(dir: &Path) -> i64 {
        let db = haruspex_core::db::InstanceDb::open(&dir.join(DATABASE)).unwrap();
        let input: haruspex_core::db::JobInput = serde_json::from_value(serde_json::json!({
            "name": "Back up", "working_dir": "", "auto_approve_tools": false,
            "job_type": "backup", "schedule_kind": "manual"
        }))
        .unwrap();
        let job = db.user().create_job(&input).unwrap();
        let run = db.user().create_job_run(job, "manual", &[]).unwrap();
        db.user().mark_run_started(run, 100).unwrap();
        run
    }

    #[test]
    fn a_restored_backup_says_its_own_run_made_it() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let run = running_run(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        let own = OwnRun {
            owner: None,
            run_id: run,
        };
        backup_into(
            src.path(),
            Box::new(FileSink::create(&file).unwrap()),
            &out.path().join("db.partial"),
            false,
            None,
            Some(&own),
            &Stop::never(),
        )
        .unwrap();
        // The live run is still going: only the copy changed.
        let live = haruspex_core::db::InstanceDb::open(&src.path().join(DATABASE)).unwrap();
        assert_eq!(live.user().get_job_run(run).unwrap().status, "running");

        let dst = tempfile::tempdir().unwrap();
        restore(dst.path(), &file, None).unwrap();
        let back = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        assert_eq!(back.user().recover_orphan_runs().unwrap(), 0);
        let restored = back.user().get_job_run(run).unwrap();
        assert_eq!(restored.status, "succeeded");
        assert!(restored
            .result_json
            .unwrap()
            .contains(haruspex_core::db::COPIED_RUN_NOTE));
    }

    #[test]
    fn a_backup_with_no_run_of_its_own_leaves_running_runs_as_they_were() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let run = running_run(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        backup(src.path(), &file, false, None).unwrap();
        let dst = tempfile::tempdir().unwrap();
        restore(dst.path(), &file, None).unwrap();
        let back = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        assert_eq!(back.user().recover_orphan_runs().unwrap(), 1);
        assert_eq!(back.user().get_job_run(run).unwrap().status, "interrupted");
    }

    #[test]
    fn a_stop_fails_the_next_write_even_inside_a_file() {
        let flag = Arc::new(AtomicBool::new(false));
        let stop = Stop::on(flag.clone());
        let mut out = stop.guard(Vec::new());
        out.write_all(b"before").unwrap();
        flag.store(true, Ordering::Relaxed);
        assert_eq!(out.write_all(b"after").unwrap_err().to_string(), STOPPED);
        assert_eq!(out.into_inner(), b"before");
        assert_eq!(stop.explain("Can't add x: whatever".into()), STOPPED);
        assert!(!Stop::never().stopped());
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

    #[cfg(unix)]
    #[test]
    fn a_restore_that_cant_move_something_aside_leaves_everything() {
        use std::os::unix::fs::PermissionsExt;
        const FOLDERS: [&str; 4] = ["images", "notebook_files", "skills", "voices"];
        let fill = |dir: &Path, text: &str| {
            let db = haruspex_core::db::InstanceDb::open(&dir.join(DATABASE)).unwrap();
            db.user().create_conversation("c1", text).unwrap();
            for folder in FOLDERS {
                std::fs::create_dir_all(dir.join(folder)).unwrap();
                std::fs::write(dir.join(folder).join("a.txt"), text).unwrap();
            }
        };
        let src = tempfile::tempdir().unwrap();
        fill(src.path(), "Backup");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        backup(src.path(), &file, false, None).unwrap();

        let dst = tempfile::tempdir().unwrap();
        fill(dst.path(), "Mine");
        // A folder that can't be written to can't move to another parent.
        let images = dst.path().join("images");
        std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(images.join("probe"), "").is_ok() {
            return; // Root: permissions stop nothing.
        }
        let result = restore(dst.path(), &file, None);
        std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o755)).unwrap();

        let err = result.err().expect("images can't be moved aside");
        assert!(err.ends_with("Nothing was changed."), "{err}");
        for folder in FOLDERS {
            let text = std::fs::read_to_string(dst.path().join(folder).join("a.txt"));
            assert_eq!(text.ok().as_deref(), Some("Mine"), "{folder}");
        }
        assert_eq!(conversations(dst.path()), vec!["Mine".to_string()]);
        assert!(!std::fs::read_dir(dst.path()).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("restore-previous-")));
    }

    #[cfg(unix)]
    #[test]
    fn undoing_names_what_it_cant_put_back() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let previous = data.join("previous");
        for folder in [
            data.join("skills"),
            data.join("voices"),
            previous.join("voices"),
            previous.join("images"),
        ] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(data.join("skills/a"), "not in the backup").unwrap();
        std::fs::write(data.join("voices/a"), "unpacked").unwrap();
        std::fs::write(previous.join("voices/a"), "mine").unwrap();
        // A folder that can't be written to can't move to another parent.
        let images = previous.join("images");
        std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(images.join("probe"), "").is_ok() {
            return; // Root: permissions stop nothing.
        }

        let stuck = Running {
            file: "b.tar.gz".into(),
            previous: "previous".into(),
            items: vec!["voices".into(), "images".into()],
            unpacking: true,
        }
        .undo(data);
        std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(stuck, ["images"]);
        let read = |name: &str| std::fs::read_to_string(data.join(name)).unwrap();
        assert_eq!(read("skills/a"), "not in the backup");
        assert_eq!(read("voices/a"), "mine");
        assert!(images.exists());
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

    /// A program another thread is starting has a copy of the lock's file
    /// until it runs. `try_clone` makes the same kind of copy.
    #[test]
    fn a_dropped_lock_is_free_while_a_starting_program_has_a_copy_of_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock(dir.path()).unwrap();
        let _copy = held.0.try_clone().unwrap();
        assert!(lock(dir.path()).is_err(), "held until it is dropped");
        drop(held);
        let _again = lock(dir.path()).unwrap();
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
    fn an_encrypted_backup_restores_only_with_its_passphrase() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        let out = tempfile::tempdir().unwrap();
        let file = out
            .path()
            .join("haruspex-backup-20261221-030000.tar.gz.enc");
        let sink = Box::new(
            crypt::EncryptSink::new(Box::new(FileSink::create(&file).unwrap()), "pw").unwrap(),
        );
        let scratch = out.path().join("db.partial");
        let (_, bytes) = backup_into(
            src.path(),
            sink,
            &scratch,
            false,
            None,
            None,
            &Stop::never(),
        )
        .unwrap();
        assert_eq!(bytes, std::fs::metadata(&file).unwrap().len());
        // Nothing inside shows.
        let raw = std::fs::read(&file).unwrap();
        assert!(crypt::starts_encrypted(&raw));
        assert!(!raw.windows(8).any(|w| w == b"manifest"));
        assert_eq!(read_manifest(&file, None).unwrap_err(), NEEDS_PASSPHRASE);
        assert_eq!(read_manifest(&file, Some("pw")).unwrap().items[0], DATABASE);

        let shown = staged::inspect(&file).unwrap();
        assert!(shown.encrypted);
        assert!(shown.app_version.is_empty());
        assert!(
            shown.created_at.starts_with("2026-12-21T03:00:00"),
            "{}",
            shown.created_at
        );

        let dst = tempfile::tempdir().unwrap();
        let db = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        db.user().create_conversation("x", "Mine").unwrap();
        drop(db);
        assert_eq!(
            restore(dst.path(), &file, None).err().unwrap(),
            NEEDS_PASSPHRASE
        );
        let err = restore(dst.path(), &file, Some("wrong")).err().unwrap();
        assert!(err.contains("Wrong passphrase"), "{err}");
        assert_eq!(conversations(dst.path()), vec!["Mine".to_string()]);

        let restored = restore(dst.path(), &file, Some("pw")).unwrap();
        assert!(restored.previous.is_some());
        assert_eq!(conversations(dst.path()), vec!["Kept".to_string()]);
        assert_eq!(
            std::fs::read_to_string(dst.path().join("notebook_files/nb/page.md")).unwrap(),
            "hello"
        );
    }

    #[test]
    fn a_cut_short_encrypted_backup_puts_everything_back() {
        let src = tempfile::tempdir().unwrap();
        instance(src.path());
        // Enough that the archive runs to several chunks.
        let big: Vec<u8> = (0..400_000u32).flat_map(|i| i.to_le_bytes()).collect();
        std::fs::write(src.path().join("notebook_files/nb/big.bin"), &big).unwrap();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz.enc");
        let sink = Box::new(
            crypt::EncryptSink::new(Box::new(FileSink::create(&file).unwrap()), "pw").unwrap(),
        );
        backup_into(
            src.path(),
            sink,
            &out.path().join("db.partial"),
            false,
            None,
            None,
            &Stop::never(),
        )
        .unwrap();
        let raw = std::fs::read(&file).unwrap();
        std::fs::write(&file, &raw[..raw.len() - 100]).unwrap();

        let dst = tempfile::tempdir().unwrap();
        let db = haruspex_core::db::InstanceDb::open(&dst.path().join(DATABASE)).unwrap();
        db.user().create_conversation("x", "Mine").unwrap();
        drop(db);
        assert!(restore(dst.path(), &file, Some("pw")).is_err());
        assert_eq!(conversations(dst.path()), vec!["Mine".to_string()]);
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
        assert!(err.contains("newer Haruspex (format"), "{err}");
    }
}
