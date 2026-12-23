//! Secrets in the operating system's own store: Secret Service on Linux
//! (GNOME Keyring, KWallet), Keychain on macOS, Credential Manager on
//! Windows. Where none works — a headless session, a Secret Service with no
//! unlocked collection — they go to an encrypted file in the app's data
//! directory instead ([`EncryptedFile`]). Where that can't be written either,
//! they are kept in memory for the session ([`session`]) and asked for again
//! after a restart. They are never put in the settings blob, which lives in
//! webview storage and `webview-store.json` (see `webview_store`).
//!
//! Values only leave the store inside Rust, with one narrow exception. The
//! frontend can ask whether a store exists, put a value in and delete one;
//! it can read one back only for the two kinds of secret the webview itself
//! uses ([`READABLE`]): inference API keys, sent by the webview's own chat
//! requests, and the remote-access token, shown as a link and QR code (and,
//! once, the image servers' old keys, [`MOVING`]). Every other stored
//! password never reaches the webview again.
//!
//! **Every call runs on a thread of its own, with a time limit.** The Secret
//! Service store drives zbus on tokio, and called from a tokio thread it can
//! deadlock (keyring-rs issue #132). A locked KWallet may also put up an
//! unlock prompt and wait on the user; past the limit the call fails rather
//! than holding up a mail fetch forever.
//!
//! Entries are named as keyring 3 named them: a Secret Service item with
//! `service` = [`SERVICE`] and `username` = the key, a Keychain generic
//! password with that service and account, a Credential Manager generic
//! credential with the target `{key}.{SERVICE}`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};

use crate::sync_util::LockExt;

/// The service every entry is filed under, unless [`use_service`] names another.
const SERVICE: &str = "com.haruspex.app";

static SERVICE_NAME: OnceLock<String> = OnceLock::new();

/// File entries under `identifier`. The app passes its own identifier, so the
/// e2e build (`com.haruspex.app.e2e`) never reads or writes the user's
/// secrets, and on macOS never meets an entry another binary owns, which
/// puts up a Keychain prompt nobody is there to answer. Call it before the
/// first secret is touched.
pub fn use_service(identifier: &str) {
    let _ = SERVICE_NAME.set(identifier.to_owned());
}

fn service() -> &'static str {
    SERVICE_NAME.get().map_or(SERVICE, String::as_str)
}

/// Long enough to answer an unlock prompt, short enough not to hang a turn.
const CALL_LIMIT: Duration = Duration::from_secs(30);

/// What the user calls the store on this platform, for error messages.
pub fn store_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "the macOS Keychain"
    } else if cfg!(windows) {
        "Windows Credential Manager"
    } else {
        "the system keychain (Secret Service)"
    }
}

/// A place secrets are kept. The system keychain in the app; memory in tests.
pub trait Store: Send + Sync {
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// The operating system's store.
pub struct Keychain;

/// Run `f` on a fresh thread and wait at most [`CALL_LIMIT`] for it.
fn on_own_thread<T: Send + 'static>(
    what: &str,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(CALL_LIMIT).unwrap_or_else(|_| {
        Err(format!(
            "{} did not answer the {what} within {} s",
            store_name(),
            CALL_LIMIT.as_secs()
        ))
    })
}

/// A fresh handle on this platform's store. For Secret Service that is a new
/// D-Bus connection per call, as keyring 3 made one per call: a shared one
/// would stay locked behind an unlock prompt the caller gave up on, and
/// would not survive the keyring daemon restarting.
#[cfg(all(unix, not(target_os = "macos")))]
fn platform_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn platform_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(windows)]
fn platform_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(not(any(unix, windows)))]
fn platform_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Err(keyring_core::Error::NotSupportedByStore(
        "no system keychain on this platform".to_string(),
    ))
}

/// The entry for `key`. keyring 3 named entries the same way on every
/// platform, so what an older build saved is still found.
fn entry(key: &str) -> Result<keyring_core::Entry, String> {
    entry_in(service(), key)
}

/// The entry for `key` under `service`.
fn entry_in(service: &str, key: &str) -> Result<keyring_core::Entry, String> {
    platform_store()
        .and_then(|store| store.build(service, key, None))
        .map_err(|e| format!("{} refused the key: {e}", store_name()))
}

/// Read one entry: its value, or None when there is none.
fn read_entry(entry: keyring_core::Result<String>) -> Result<Option<String>, String> {
    match entry {
        Ok(v) => Ok(Some(v)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("{} refused the read: {e}", store_name())),
    }
}

impl Store for Keychain {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let (key, value) = (key.to_string(), value.to_string());
        on_own_thread("write", move || {
            entry(&key)?
                .set_password(&value)
                .map_err(|e| format!("{} refused the write: {e}", store_name()))
        })
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let key = key.to_string();
        on_own_thread("read", move || read_entry(entry(&key)?.get_password()))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        let key = key.to_string();
        on_own_thread("delete", move || match entry(&key)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("{} refused the delete: {e}", store_name())),
        })
    }
}

/// The system keychain's entries under a service other than this process's
/// own, read only: what [`move_from_service`] copies from.
struct OtherService(String);

impl Store for OtherService {
    fn set(&self, _key: &str, _value: &str) -> Result<(), String> {
        Err(format!("{} is only read", self.0))
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let (service, key) = (self.0.clone(), key.to_string());
        on_own_thread("read", move || {
            read_entry(entry_in(&service, &key)?.get_password())
        })
    }

    fn delete(&self, _key: &str) -> Result<(), String> {
        Err(format!("{} is only read", self.0))
    }
}

/// What every entry [`probe`] writes is named, before its number.
const PROBE_PREFIX: &str = "haruspex:probe:";

/// Whether a store works here: write a probe, read it back, delete it. A
/// Secret Service with no unlocked collection, or a headless session with
/// none at all, fails one of the three.
///
/// Each probe writes an entry of its own. macOS only lets the app that made
/// a Keychain entry touch it without asking, and to the Keychain every
/// rebuilt dev binary is a new app: a fixed key left behind by one run that
/// never reached the delete had every later build prompting for the login
/// password, several times, before anything was saved.
pub fn probe(store: &dyn Store) -> bool {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let key = format!(
        "{PROBE_PREFIX}{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let ok =
        store.set(&key, "probe").is_ok() && matches!(store.get(&key), Ok(Some(v)) if v == "probe");
    let _ = store.delete(&key);
    ok
}

/// [`probe`] of the system keychain, once per process.
pub fn keychain_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let ok = probe(&Keychain);
        if !ok {
            log::warn!(
                "No usable {}; secrets go to an encrypted file instead",
                store_name()
            );
        } else if let Some(dir) = DATA_DIR.get() {
            if let Err(e) = apply_pending(&EncryptedFile::new(dir.clone()), &Keychain) {
                log::warn!("could not bring {} up to date: {e}", store_name());
            }
        }
        ok
    })
}

/// Secrets in a file of their own, encrypted with AES-256-GCM under a random
/// key kept in a second file beside it: owner-only on Unix, and on Windows
/// wrapped with DPAPI, which ties it to the user's Windows login.
///
/// What this protects against, honestly: anything that can read the
/// webview's storage — a cross-site-scripting bug, an extension of the
/// webview, a copy of the browser profile — and a casual look at the data
/// directory; on Windows also a copy of the disk read without the user's
/// login. On Linux and macOS it does not protect against someone who can read
/// the user's files, since the key sits next to the data: nothing tied to the
/// OS is available to protect it with when there is no keychain. That is the
/// keychain's job, and it is always preferred when it works.
pub struct EncryptedFile {
    /// None before [`init`] names the app data directory: nothing is written
    /// then, rather than to a folder in the shared temp dir that another user
    /// could make first.
    dir: Option<PathBuf>,
    /// One writer at a time: every write rewrites the whole file. Shared by
    /// every store on the same folder ([`folder_lock`]), since each call
    /// opens its own.
    lock: Arc<Mutex<()>>,
}

const SECRETS_FILE: &str = "secrets.bin";
const KEY_FILE: &str = "secrets.key";

/// The lock for the secrets file and its key in `dir`, one per folder.
fn folder_lock(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock_or_recover()
        .entry(dir.to_path_buf())
        .or_default()
        .clone()
}

/// What was done to a secret while the keychain couldn't be reached, so the
/// keychain's own copy is the older one. Kept in the secrets file beside the
/// secrets, under [`PENDING_PREFIX`] and the secret's name.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending {
    Set,
    Deleted,
}

const PENDING_PREFIX: &str = "haruspex:pending:";
const PENDING_SET: &str = "set";
const PENDING_DELETED: &str = "deleted";

fn pending_key(key: &str) -> String {
    format!("{PENDING_PREFIX}{key}")
}

fn pending_in(map: &HashMap<String, String>, key: &str) -> Option<Pending> {
    match map.get(&pending_key(key))?.as_str() {
        PENDING_SET => Some(Pending::Set),
        PENDING_DELETED => Some(Pending::Deleted),
        _ => None,
    }
}

impl EncryptedFile {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            lock: folder_lock(&dir),
            dir: Some(dir),
        }
    }

    /// A file store with no folder yet: reads find nothing, writes fail.
    fn unplaced() -> Self {
        Self {
            dir: None,
            lock: Arc::default(),
        }
    }

    fn dir(&self) -> Result<&Path, String> {
        self.dir
            .as_deref()
            .ok_or_else(|| "The secret file has no folder yet".to_string())
    }

    /// Whether the secrets file exists. False before [`init`].
    fn exists(&self) -> bool {
        self.dir
            .as_deref()
            .is_some_and(|d| d.join(SECRETS_FILE).exists())
    }

    fn key(&self) -> Result<LessSafeKey, String> {
        let path = self.dir()?.join(KEY_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(stored) => unwrap_key(&path, stored)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut b = vec![0u8; KEY_LEN];
                SystemRandom::new()
                    .fill(&mut b)
                    .map_err(|_| "no random source for a secrets key".to_string())?;
                write_private(&path, &wrap_key(&b)?)?;
                b
            }
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        let unbound =
            UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| "bad secrets key".to_string())?;
        Ok(LessSafeKey::new(unbound))
    }

    fn load(&self, key: &LessSafeKey) -> Result<HashMap<String, String>, String> {
        let path = self.dir()?.join(SECRETS_FILE);
        let mut data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
            Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
        };
        if data.len() < NONCE_LEN {
            return Err(format!("{} is damaged", path.display()));
        }
        let mut body = data.split_off(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(&data).map_err(|_| "bad nonce".to_string())?;
        let plain = key
            .open_in_place(nonce, Aad::empty(), &mut body)
            .map_err(|_| format!("{} could not be decrypted", path.display()))?;
        serde_json::from_slice(plain).map_err(|e| format!("{} is damaged: {e}", path.display()))
    }

    fn save(&self, key: &LessSafeKey, map: &HashMap<String, String>) -> Result<(), String> {
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "no random source for a nonce".to_string())?;
        let mut body = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut body)
            .map_err(|_| "could not encrypt the secrets file".to_string())?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        write_private(&self.dir()?.join(SECRETS_FILE), &out)
    }

    /// What the file holds, read under the lock. Empty when there is none.
    fn read(&self) -> Result<HashMap<String, String>, String> {
        let _guard = self.lock.lock_or_recover();
        if !self.exists() {
            return Ok(HashMap::new());
        }
        let k = self.key()?;
        self.load(&k)
    }

    /// Every key the file holds, for a backup. Empty before [`init`].
    pub fn keys(&self) -> Result<Vec<String>, String> {
        Ok(self
            .read()?
            .into_keys()
            .filter(|k| !k.starts_with(PENDING_PREFIX))
            .collect())
    }

    /// Whether `key` was changed here while the keychain couldn't be.
    fn pending(&self, key: &str) -> Result<Option<Pending>, String> {
        Ok(pending_in(&self.read()?, key))
    }

    /// Set `key`, newer than what the keychain may hold.
    fn set_pending(&self, key: &str, value: &str) -> Result<(), String> {
        self.update(|m| {
            m.insert(key.to_string(), value.to_string());
            m.insert(pending_key(key), PENDING_SET.to_string());
        })
    }

    /// Delete `key`, and remember to delete the keychain's copy.
    fn delete_pending(&self, key: &str) -> Result<(), String> {
        self.update(|m| {
            m.remove(key);
            m.insert(pending_key(key), PENDING_DELETED.to_string());
        })
    }

    fn update(&self, f: impl FnOnce(&mut HashMap<String, String>)) -> Result<(), String> {
        let _guard = self.lock.lock_or_recover();
        let key = self.key()?;
        let mut map = self.load(&key)?;
        f(&mut map);
        self.save(&key, &map)
    }
}

const KEY_LEN: usize = 32;

/// The key as it is written to disk: wrapped with DPAPI on Windows, as is
/// elsewhere (where the file's owner-only mode is what there is).
fn wrap_key(key: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        dpapi::protect(key)
    }
    #[cfg(not(windows))]
    {
        Ok(key.to_vec())
    }
}

/// The key from what is on disk. A bare 32-byte key on Windows was written
/// before DPAPI wrapping: it is used, and rewritten wrapped.
fn unwrap_key(path: &Path, stored: Vec<u8>) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        if stored.len() == KEY_LEN {
            if let Err(e) = write_private(path, &dpapi::protect(&stored)?) {
                log::warn!("could not rewrap the secrets key with DPAPI: {e}");
            }
            return Ok(stored);
        }
        let key = dpapi::unprotect(&stored)
            .map_err(|e| format!("{} could not be unlocked: {e}", path.display()))?;
        if key.len() != KEY_LEN {
            return Err(format!("{} is not a key", path.display()));
        }
        Ok(key)
    }
    #[cfg(not(windows))]
    {
        if stored.len() != KEY_LEN {
            return Err(format!("{} is not a key", path.display()));
        }
        Ok(stored)
    }
}

/// DPAPI (`CryptProtectData`), scoped to the current user: only this user's
/// login can unwrap what it wraps, and a copy of the disk can't.
#[cfg(windows)]
pub mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        call(data, true)
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        call(data, false)
    }

    fn call(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| "too much data for DPAPI")?,
            // DPAPI only reads its input.
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points at `data`, alive for the call; the optional
        // arguments are null; `output` is written by the call and freed below
        // with LocalFree, as the API requires.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if ok == 0 {
            return Err(format!("DPAPI failed: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: on success `output` holds `cbData` bytes DPAPI allocated.
        let bytes =
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe {
            LocalFree(output.pbData.cast());
        }
        Ok(bytes)
    }
}

/// Write `bytes` to `path` atomically, readable by the owner only on Unix.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::file_util::write_private_atomic(path, bytes).map_err(|e| format!("Could not write {e}"))
}

impl Store for EncryptedFile {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.update(|m| {
            m.insert(key.to_string(), value.to_string());
        })
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.read()?.remove(key))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        if !self.exists() {
            return Ok(());
        }
        self.update(|m| {
            m.remove(key);
            m.remove(&pending_key(key));
        })
    }
}

/// Make in `keychain` the changes `file` took while it couldn't be reached.
/// A secret's copy stays in the file, as one saved there always has: another
/// process on this folder may have no keychain. What isn't applied stays
/// pending, and reads go by it.
fn apply_pending(file: &EncryptedFile, keychain: &dyn Store) -> Result<(), String> {
    let map = file.read()?;
    for name in map.keys().filter_map(|k| k.strip_prefix(PENDING_PREFIX)) {
        match (pending_in(&map, name), map.get(name)) {
            (Some(Pending::Set), Some(value)) => keychain.set(name, value)?,
            (Some(Pending::Deleted), _) => keychain.delete(name)?,
            _ => {}
        }
        file.update(|m| {
            // Not when it changed again meanwhile.
            if m.get(name) == map.get(name) {
                m.remove(&pending_key(name));
            }
        })?;
    }
    Ok(())
}

/// The keychain where it works, the encrypted file otherwise, and memory for
/// the session where neither can be written. Reads look in all three, so a
/// secret written while the keychain was locked is still found once it
/// opens; deletes clear all three. A change made while it was locked is
/// marked in the file ([`Pending`]) and wins over the keychain's older copy.
pub struct Layered<K: Store> {
    keychain: Option<K>,
    file: EncryptedFile,
    session: Option<&'static Memory>,
}

impl<K: Store> Layered<K> {
    /// `key`'s value for a backup: an error when the store that may hold it
    /// can't be read, where [`Store::get`] makes do with what it finds.
    fn get_or_say_why(&self, key: &str) -> Result<Option<String>, String> {
        let pending = self.file.pending(key);
        match (&self.keychain, pending) {
            (_, Ok(Some(Pending::Deleted))) => Ok(None),
            (_, Ok(Some(Pending::Set))) => self.file.get(key),
            (Some(k), _) => match k.get(key)? {
                Some(v) => Ok(Some(v)),
                None => self.file.get(key),
            },
            (None, _) => self.file.get(key)?.map(Some).ok_or_else(|| {
                format!(
                    "{} isn't available. Unlock it and restart Haruspex, or enter the secret again",
                    store_name()
                )
            }),
        }
    }
}

impl<K: Store> Store for Layered<K> {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        match &self.keychain {
            Some(k) => {
                k.set(key, value)?;
                // An older copy in the file would otherwise outlive this one
                // as soon as the keychain fails a read.
                // One marked newer than the keychain's would win at once.
                match self.file.delete(key) {
                    Err(e) if matches!(self.file.pending(key), Ok(Some(_))) => Err(e),
                    _ => Ok(()),
                }
            }
            None => match (self.file.set_pending(key, value), self.session) {
                (Ok(()), _) => Ok(()),
                // Nowhere that lasts: keep it for this session rather than
                // anywhere a setting would put it. `secret_store_kind` says
                // "none", and Settings says it will be asked for again.
                (Err(e), Some(session)) => {
                    log::warn!("secret {key} kept in memory only: {e}");
                    session.set(key, value)
                }
                (Err(e), None) => Err(e),
            },
        }
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        if let Some(k) = &self.keychain {
            match self.file.pending(key) {
                Ok(Some(Pending::Deleted)) => return Ok(None),
                Ok(Some(Pending::Set)) => {}
                _ => {
                    if let Ok(Some(v)) = k.get(key) {
                        return Ok(Some(v));
                    }
                }
            }
        }
        let from_file = self.file.get(key);
        if let Ok(Some(v)) = &from_file {
            return Ok(Some(v.clone()));
        }
        if let Some(Some(v)) = self.session.map(|m| m.get(key).ok().flatten()) {
            return Ok(Some(v));
        }
        from_file
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        if let Some(session) = self.session {
            let _ = session.delete(key);
        }
        if let Some(k) = &self.keychain {
            k.delete(key)?;
            return self.file.delete(key);
        }
        if key.starts_with(PROBE_PREFIX) {
            return self.file.delete(key);
        }
        match self.file.delete_pending(key) {
            // Nowhere to write at all: there is no file copy to delete.
            Err(e) if !self.file.exists() => {
                log::warn!("secret {key} may still be in {}: {e}", store_name());
                Ok(())
            }
            deleted => deleted,
        }
    }
}

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Tell the store where the encrypted file goes. Called once at startup with
/// the app data directory; until then only the keychain is used.
pub fn init(app_data_dir: PathBuf) {
    let _ = DATA_DIR.set(app_data_dir);
}

/// The names (never the values) of the secrets saved or read on this
/// machine, in `secret-keys.json` in the data directory, so a backup can
/// find them: a system keychain can't be asked what it holds for us. A
/// secret saved in the keychain by a build older than this joins the list
/// the first time it is read.
pub struct KeyIndex {
    path: PathBuf,
    keys: Mutex<Option<BTreeSet<String>>>,
}

const INDEX_FILE: &str = "secret-keys.json";

impl KeyIndex {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(INDEX_FILE),
            keys: Mutex::new(None),
        }
    }

    fn with_keys<T>(&self, f: impl FnOnce(&mut BTreeSet<String>) -> T) -> T {
        let mut guard = self.keys.lock_or_recover();
        let keys = guard.get_or_insert_with(|| {
            std::fs::read(&self.path)
                .ok()
                .and_then(|b| serde_json::from_slice::<BTreeSet<String>>(&b).ok())
                .unwrap_or_default()
        });
        f(keys)
    }

    /// Record that `key` is (or no longer is) stored. Writes only on a change.
    pub fn note(&self, key: &str, present: bool) {
        if key.starts_with(PROBE_PREFIX) {
            return;
        }
        self.with_keys(|keys| {
            let changed = if present {
                keys.insert(key.to_string())
            } else {
                keys.remove(key)
            };
            if changed {
                let bytes = serde_json::to_vec_pretty(&*keys).unwrap_or_default();
                if let Err(e) = write_private(&self.path, &bytes) {
                    log::warn!("could not update the list of saved secrets: {e}");
                }
            }
        });
    }

    pub fn keys(&self) -> Vec<String> {
        self.with_keys(|keys| keys.iter().cloned().collect())
    }
}

/// The index for the data directory [`init`] named, if it has been named.
fn key_index() -> Option<&'static KeyIndex> {
    static INDEX: OnceLock<KeyIndex> = OnceLock::new();
    let dir = DATA_DIR.get()?;
    Some(INDEX.get_or_init(|| KeyIndex::new(dir)))
}

fn note_key(key: &str, present: bool) {
    if let Some(index) = key_index() {
        index.note(key, present);
    }
}

/// The file in the data directory that says [`move_from_service`] is done.
const MOVED_FILE: &str = "secret-service-moved";

/// Copy the secrets this data directory's index names from the system
/// keychain's `old` service to this process's own ([`use_service`]), once.
///
/// The server filed its entries under the desktop app's service until it had
/// one of its own, so on a computer that runs both, each overwrote the
/// other's. The old entries stay where they are: the desktop app may be
/// using them. Only the keychain needs this, since the encrypted file is
/// already the data directory's own. Returns how many were copied. Blocking:
/// call it off the async runtime.
pub fn move_from_service(old: &str) -> Result<usize, String> {
    let Some(dir) = DATA_DIR.get() else {
        return Err("The secret store has no data folder yet".into());
    };
    let marker = dir.join(MOVED_FILE);
    if old == service() || marker.exists() {
        return Ok(0);
    }
    let names: BTreeSet<String> = key_index()
        .map(|i| i.keys())
        .unwrap_or_default()
        .into_iter()
        .collect();
    if names.is_empty() {
        write_private(&marker, old.as_bytes())?;
        return Ok(0);
    }
    // Asked again at the next start: a keychain that is locked now may
    // open later, and the entries are only there.
    if !keychain_available() {
        return Ok(0);
    }
    let n = copy_missing(&names, &OtherService(old.to_string()), &Keychain)?;
    write_private(&marker, old.as_bytes())?;
    Ok(n)
}

/// Copy each of `names` that `from` holds and `to` doesn't yet. A value
/// already in `to` was saved under the new name, so it is the newer one.
fn copy_missing(
    names: &BTreeSet<String>,
    from: &dyn Store,
    to: &dyn Store,
) -> Result<usize, String> {
    let mut n = 0;
    for name in names {
        if to.get(name)?.is_some() {
            continue;
        }
        if let Some(value) = from.get(name)? {
            to.set(name, &value)
                .map_err(|e| format!("Could not move the saved secret {name}: {e}"))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Every secret this machine's store holds that Haruspex knows the name of
/// (the index and the encrypted file's own keys), with its value, for an
/// instance backup. An error when one of them can't be read, rather than a
/// backup without it. Blocking: call it off the async runtime.
pub fn export_all() -> Result<std::collections::BTreeMap<String, String>, String> {
    export_prefixed("")
}

/// [`export_all`], for the secrets whose names start with `prefix` alone (a
/// user's `u:<id>:`, for exporting them). Blocking.
pub fn export_prefixed(prefix: &str) -> Result<std::collections::BTreeMap<String, String>, String> {
    let names: Vec<String> = known_names()
        .into_iter()
        .filter(|n| n.starts_with(prefix))
        .collect();
    let mut out = std::collections::BTreeMap::new();
    if names.is_empty() {
        return Ok(out);
    }
    let store = lasting_store();
    for name in names {
        match store.get_or_say_why(&name) {
            Ok(Some(v)) => {
                out.insert(name, v);
            }
            Ok(None) => {}
            Err(e) => return Err(format!("Could not read the saved secret {name}: {e}")),
        }
    }
    Ok(out)
}

/// The names of every secret Haruspex knows it saved: the index's, and the
/// encrypted file's own keys.
fn known_names() -> BTreeSet<String> {
    let mut names: BTreeSet<String> = key_index()
        .map(|i| i.keys())
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Some(dir) = DATA_DIR.get() {
        names.extend(EncryptedFile::new(dir.clone()).keys().unwrap_or_else(|e| {
            log::warn!("could not list the secrets file: {e}");
            Vec::new()
        }));
    }
    names
}

/// Delete every saved secret whose name starts with `prefix` (a removed
/// user's `u:<id>:`), from every tier. Returns how many there were.
/// Blocking: call it off the async runtime.
pub fn delete_prefixed(prefix: &str) -> Result<usize, String> {
    if prefix.is_empty() {
        return Err("No prefix to delete secrets under".into());
    }
    let names: Vec<String> = known_names()
        .into_iter()
        .filter(|n| n.starts_with(prefix))
        .collect();
    if names.is_empty() {
        return Ok(0);
    }
    let store = store();
    let mut n = 0;
    for name in names {
        store
            .delete(&name)
            .map_err(|e| format!("Could not delete the saved secret {name}: {e}"))?;
        note_key(&name, false);
        cache().lock_or_recover().remove(&name);
        n += 1;
    }
    Ok(n)
}

/// Put secrets from a backup into this machine's store, where it keeps
/// what lasts: all of them, or none when one can't be saved. Blocking: call
/// it off the async runtime.
pub fn import_all(secrets: &std::collections::BTreeMap<String, String>) -> Result<usize, String> {
    set_all(&lasting_store(), secrets)?;
    for key in secrets.keys() {
        note_key(key, true);
    }
    Ok(secrets.len())
}

/// Set every one of `secrets` in `store`. When one fails, it and those set
/// before it go back to what they were.
fn set_all(
    store: &dyn Store,
    secrets: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let mut before: Vec<(&String, Result<Option<String>, String>)> = Vec::new();
    for (key, value) in secrets {
        let old = store.get(key);
        if let Err(e) = store.set(key, value) {
            // It may have been kept all the same.
            if matches!(store.get(key), Ok(Some(v)) if v == *value) {
                before.push((key, old));
            }
            for (key, old) in before {
                let undone = match old {
                    Ok(Some(v)) => store.set(key, &v),
                    Ok(None) => store.delete(key),
                    Err(e) => Err(e),
                };
                if let Err(e) = undone {
                    log::warn!("could not put the secret {key} back: {e}");
                }
            }
            return Err(format!("Could not save the secret {key}: {e}"));
        }
        before.push((key, old));
    }
    Ok(())
}

/// Secrets kept for this run only, where nothing that lasts can be written.
fn session() -> &'static Memory {
    static SESSION: OnceLock<Memory> = OnceLock::new();
    SESSION.get_or_init(Memory::default)
}

/// The store every secret goes through.
pub fn store() -> Layered<Keychain> {
    Layered {
        session: Some(session()),
        ..lasting_store()
    }
}

/// [`store`] without the session tier: only what survives a restart. What
/// [`available`] and [`store_kind`] probe, so moving a secret out
/// of the settings never moves it somewhere a restart would lose it.
fn lasting_store() -> Layered<Keychain> {
    Layered {
        session: None,
        keychain: keychain_available().then_some(Keychain),
        file: DATA_DIR
            .get()
            .cloned()
            .map_or_else(EncryptedFile::unplaced, EncryptedFile::new),
    }
}

/// Values read this run, so a credential used on every request (a search
/// key, a proxy password) costs one keychain round trip, not one per request.
/// Every write and delete through the commands below clears its entry.
fn cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Every secret value seen this session: read, written, or handed over by the
/// webview from its inline settings. Kept apart from the cache and never
/// emptied, so a key the user rotated or deleted is still blanked out of a log
/// line written while it was in use.
fn seen() -> &'static Mutex<HashSet<String>> {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}

fn core_redactor() -> &'static Mutex<Option<haruspex_core::secrets::SecretRedactor>> {
    static CORE_REDACTOR: OnceLock<Mutex<Option<haruspex_core::secrets::SecretRedactor>>> =
        OnceLock::new();
    CORE_REDACTOR.get_or_init(Default::default)
}

/// Bind `HaruspexCore`'s `SecretRedactor` so every secret read or written during
/// the session is automatically registered for redaction across HTTP responses,
/// tool outputs, and job errors.
pub fn attach_core_redactor(redactor: haruspex_core::secrets::SecretRedactor) {
    redactor.register_all(known_values());
    *core_redactor().lock_or_recover() = Some(redactor);
}

fn remember(value: &str) {
    if !value.is_empty() {
        seen().lock_or_recover().insert(value.to_string());
        if let Some(ref redactor) = *core_redactor().lock_or_recover() {
            redactor.register(value);
        }
    }
}

/// Add secrets Rust never stores itself (the webview's inline settings, on a
/// computer with no secret store) to what [`known_values`] blanks out.
pub fn note_values(values: &[String]) {
    for v in values {
        remember(v);
    }
}

/// Every secret value seen this session, so a report can blank out the exact
/// strings rather than only the shapes credentials usually take.
pub fn known_values() -> Vec<String> {
    let mut all: HashSet<String> = seen().lock_or_recover().clone();
    all.extend(cache().lock_or_recover().values().cloned());
    all.into_iter().collect()
}

/// A secret's value, from the cache or the store, read off the async runtime.
/// `Ok(None)` when nothing is stored under `key`.
pub async fn get(key: &str) -> Result<Option<String>, String> {
    if let Some(v) = cache().lock_or_recover().get(key) {
        return Ok(Some(v.clone()));
    }
    let k = key.to_string();
    let found = tokio::task::spawn_blocking(move || store().get(&k))
        .await
        .map_err(|e| e.to_string())??;
    if let Some(v) = &found {
        remember(v);
        note_key(key, true);
        cache().lock_or_recover().insert(key.to_string(), v.clone());
    }
    Ok(found)
}

/// [`get`] for a caller that cannot await, such as building a proxied HTTP
/// client. Blocks on the store only on a cache miss.
pub fn get_blocking(key: &str) -> Result<Option<String>, String> {
    if let Some(v) = cache().lock_or_recover().get(key) {
        return Ok(Some(v.clone()));
    }
    let found = store().get(key)?;
    if let Some(v) = &found {
        remember(v);
        note_key(key, true);
        cache().lock_or_recover().insert(key.to_string(), v.clone());
    }
    Ok(found)
}

/// Seed the cache, so a test can resolve a secret without a real store.
/// Other crates' tests reach it through the `test-util` feature.
#[cfg(any(test, feature = "test-util"))]
pub fn seed_for_test(key: &str, value: &str) {
    remember(value);
    cache()
        .lock_or_recover()
        .insert(key.to_string(), value.to_string());
}

/// Desktop [`haruspex_core::secrets::SecretStore`] backed by OS keychain + encrypted file fallback.
#[derive(Clone, Default)]
pub struct AppSecretStore;

impl haruspex_core::secrets::SecretStore for AppSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
        get_blocking(key)
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), String> {
        remember(value);
        store().set(key, value)?;
        note_key(key, true);
        cache()
            .lock_or_recover()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), String> {
        store().delete(key)?;
        note_key(key, false);
        cache().lock_or_recover().remove(key);
        Ok(())
    }

    fn known_secret_values(&self) -> Vec<String> {
        known_values()
    }
}

/// [`get`], for a secret a setting says exists: missing is an error naming
/// what to re-enter.
pub async fn require(key: &str, what: &str) -> Result<String, String> {
    get(key).await?.ok_or_else(|| {
        format!("The saved {what} is missing from Haruspex's secret store — enter it again.")
    })
}

/// Check a secret reference that came in a setting from the webview (an
/// account's `password_ref`, say) before reading it: it must be a key of
/// `namespace`, the kind that setting holds. Rust sends what it reads to a
/// host the same setting names, so without this a webview that could write
/// settings could point an email account at a `dav:` or `peer:` secret and
/// have it sent to a server of its choosing, around [`webview_get`]'s
/// [`READABLE`] list.
pub fn check_ref(key: &str, namespace: &str) -> Result<(), String> {
    debug_assert!(
        NAMESPACES.contains(&namespace),
        "{namespace} is not a namespace"
    );
    if key.len() > namespace.len() && key.starts_with(namespace) {
        Ok(())
    } else {
        Err(format!(
            "A saved password points at the wrong kind of secret ({key:?}); enter it again."
        ))
    }
}

pub use haruspex_core::secrets::{is_personal, owned_key, PERSONAL_NAMESPACES};

/// Where a key a browser names is kept, for the server user `user` calling:
/// a personal one under their prefix; any other only for an admin, since it
/// is everyone's. On the desktop and a server with no users, as it is.
pub fn key_for_caller(user: Option<&str>, admin: bool, key: &str) -> Result<String, String> {
    check_key(key)?;
    if user.is_some() && !is_personal(key) && !admin {
        return Err("Only an admin can change this: it applies to everyone on this server.".into());
    }
    owned_key(user, key)
}

/// The kinds of secret, by key prefix. One namespace per kind, so a webview
/// bug cannot overwrite an entry it does not own, and a fixed list, so a key
/// the app does not use cannot be written at all.
const NAMESPACES: &[&str] = &[
    "email:",
    "dav:",
    "mcp:",
    "apikey:",
    "proxy:",
    "brave:",
    // Only read and deleted now, by the move in [`MOVING`].
    "comfy:",
    "lemonade:",
    "remote:",
    "camera:",
    "peer:",
    "backup:",
];

/// The namespaces the webview may read back, because it is what uses them:
/// inference requests (streaming chat, the model list, the server probe) are
/// made from the webview with the key as `Authorization: Bearer`, and the
/// remote-access token is shown as the guest link and its QR code.
///
/// Keeping these in Rust would mean routing inference through a localhost
/// proxy that adds the key (Tauri's custom schemes can't stream). Weighed in
/// #495 and not done: script running in the main window could still *use* a
/// key through such a proxy, and getting script there is already hard. The
/// window's CSP allows `script-src 'self'` only, rendered markdown is
/// sanitized, and model-written HTML runs in a sandboxed, opaque-origin
/// iframe with no IPC (`artifact_frame.rs`). Every other secret never reaches
/// the webview.
const READABLE: &[&str] = &["apikey:", "remote:"];

/// ComfyUI's and Lemonade's keys from before the image model list, readable so
/// the webview can make each a named key (an `apikey:` secret, which it reads
/// anyway) and then delete it (`src/lib/image/keys.ts`). Exact keys, not
/// namespaces. Goes when that move does.
const MOVING: &[&str] = &["comfy:key", "lemonade:key"];

/// Read a secret the webview itself needs. Refused for every other kind.
pub async fn webview_get(key: String) -> Result<Option<String>, String> {
    check_key(&key)?;
    if !READABLE.iter().any(|ns| key.starts_with(ns)) && !MOVING.contains(&key.as_str()) {
        return Err(format!("{key:?} is not readable from the webview"));
    }
    get(&key).await
}

/// Keys the frontend may write.
fn check_key(key: &str) -> Result<(), String> {
    let ok = NAMESPACES
        .iter()
        .any(|ns| key.len() > ns.len() && key.starts_with(ns))
        && key.len() <= 200
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_:.@".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!("Not a secret key Haruspex uses: {key:?}"))
    }
}

/// Whether secrets can be kept somewhere that lasts on this machine: the
/// keychain works, or the encrypted file can be written. (Where neither does,
/// [`webview_set`] still takes a secret, for the session only.)
pub async fn available() -> bool {
    tokio::task::spawn_blocking(|| probe(&lasting_store()))
        .await
        .unwrap_or(false)
}

/// Where secrets go on this machine, for the settings copy: `"keychain"`,
/// `"file"` (the encrypted fallback) or `"none"` when neither works, and they
/// are kept in memory until the app closes.
pub async fn store_kind() -> &'static str {
    tokio::task::spawn_blocking(|| {
        if keychain_available() {
            "keychain"
        } else if probe(&lasting_store()) {
            "file"
        } else {
            "none"
        }
    })
    .await
    .unwrap_or("none")
}

/// Store a secret the webview sends, under a key of a known namespace.
pub async fn webview_set(key: String, value: String) -> Result<(), String> {
    check_key(&key)?;
    set(&key, &value).await
}

/// Delete a secret the webview names. One that is not there is already
/// deleted.
pub async fn webview_delete(key: String) -> Result<(), String> {
    check_key(&key)?;
    delete(&key).await
}

/// Store a secret Rust itself obtained, such as a sign-in's tokens.
pub async fn set(key: &str, value: &str) -> Result<(), String> {
    remember(value);
    cache().lock_or_recover().remove(key);
    let (key, value) = (key.to_string(), value.to_string());
    tokio::task::spawn_blocking(move || {
        store().set(&key, &value)?;
        note_key(&key, true);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delete a secret Rust itself stored. One that is not there is already
/// deleted.
pub async fn delete(key: &str) -> Result<(), String> {
    cache().lock_or_recover().remove(key);
    let key = key.to_string();
    tokio::task::spawn_blocking(move || {
        store().delete(&key)?;
        note_key(&key, false);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Secrets in memory: the session tier of [`store`], and a stand-in store in
/// tests, where `refuse` makes every write fail, as a keychain with no
/// unlocked collection does.
#[derive(Default)]
pub struct Memory {
    pub refuse: bool,
    map: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl Store for Memory {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.refuse {
            return Err("refused".into());
        }
        self.map
            .lock_or_recover()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock_or_recover().get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.map.lock_or_recover().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_ref_must_be_of_its_settings_kind() {
        assert!(check_ref("email:acct-1", "email:").is_ok());
        assert!(check_ref("dav:acct-1", "email:").is_err());
        assert!(check_ref("peer:token", "camera:").is_err());
        // The bare prefix names no secret.
        assert!(check_ref("email:", "email:").is_err());
        assert!(check_ref("", "proxy:").is_err());
    }

    use super::*;
    use crate::test_util::temp_dir;

    const ANN: &str = "0b9e1c1e-3a52-4f43-9d4c-6a1f2c5d7e80";

    #[test]
    fn moving_copies_only_what_the_new_service_lacks() {
        let old = Memory::default();
        old.set("apikey:a", "old-a").unwrap();
        old.set("apikey:b", "old-b").unwrap();
        old.set("desktop:only", "theirs").unwrap();
        let new = Memory::default();
        new.set("apikey:b", "new-b").unwrap();
        let names: BTreeSet<String> = ["apikey:a", "apikey:b", "apikey:gone"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(copy_missing(&names, &old, &new).unwrap(), 1);
        assert_eq!(new.get("apikey:a").unwrap().as_deref(), Some("old-a"));
        // Saved under the new name already: that one is kept.
        assert_eq!(new.get("apikey:b").unwrap().as_deref(), Some("new-b"));
        // Not in the index: the desktop app's, left alone.
        assert_eq!(new.get("desktop:only").unwrap(), None);
        // The old entries stay for the desktop app.
        assert_eq!(old.get("apikey:a").unwrap().as_deref(), Some("old-a"));
    }

    #[test]
    fn a_move_that_cannot_write_says_so() {
        let old = Memory::default();
        old.set("apikey:a", "old-a").unwrap();
        let new = Memory {
            refuse: true,
            ..Memory::default()
        };
        let names = BTreeSet::from(["apikey:a".to_string()]);
        assert!(copy_missing(&names, &old, &new).is_err());
    }

    #[test]
    fn a_users_passwords_are_kept_under_their_prefix() {
        assert_eq!(owned_key(None, "email:e1").unwrap(), "email:e1");
        assert_eq!(
            owned_key(Some(ANN), "email:e1").unwrap(),
            format!("u:{ANN}:email:e1")
        );
        assert_eq!(
            owned_key(Some(ANN), "dav:d1").unwrap(),
            format!("u:{ANN}:dav:d1")
        );
        // The instance's own secrets are everyone's.
        assert_eq!(owned_key(Some(ANN), "proxy:pw").unwrap(), "proxy:pw");
        assert!(owned_key(Some("../x"), "email:e1").is_err());
    }

    #[test]
    fn a_user_changes_only_their_own_secrets() {
        assert_eq!(
            key_for_caller(Some(ANN), false, "email:e1").unwrap(),
            format!("u:{ANN}:email:e1")
        );
        assert!(key_for_caller(Some(ANN), false, "apikey:k1").is_err());
        assert_eq!(
            key_for_caller(Some(ANN), true, "apikey:k1").unwrap(),
            "apikey:k1"
        );
        // A browser can't name a prefixed key itself.
        assert!(key_for_caller(Some(ANN), true, &format!("u:{ANN}:email:e1")).is_err());
        assert_eq!(
            key_for_caller(None, false, "apikey:k1").unwrap(),
            "apikey:k1"
        );
    }

    #[test]
    fn a_secret_stays_known_once_it_leaves_the_cache() {
        seed_for_test("apikey:rotated-test", "old-rotated-value-1");
        // What webview_set and webview_delete do to the cache.
        cache().lock_or_recover().remove("apikey:rotated-test");
        assert!(known_values().contains(&"old-rotated-value-1".to_string()));
    }

    #[test]
    fn values_noted_from_the_webview_are_known() {
        note_values(&["noted-inline-value-9".to_string(), String::new()]);
        let known = known_values();
        assert!(known.contains(&"noted-inline-value-9".to_string()));
        assert!(!known.contains(&String::new()));
    }

    #[test]
    fn an_unplaced_file_store_finds_nothing_and_writes_nothing() {
        let f = EncryptedFile::unplaced();
        assert_eq!(f.get("email:a").unwrap(), None);
        assert!(f.set("email:a", "pw").is_err());
        assert!(f.delete("email:a").is_ok());
    }

    #[test]
    fn a_secret_round_trips() {
        let m = Memory::default();
        m.set("email:a", "pw").unwrap();
        assert_eq!(m.get("email:a").unwrap(), Some("pw".into()));
        m.delete("email:a").unwrap();
        assert_eq!(m.get("email:a").unwrap(), None);
    }

    #[test]
    fn a_store_that_refuses_writes_is_unavailable() {
        assert!(probe(&Memory::default()));
        assert!(!probe(&Memory {
            refuse: true,
            ..Default::default()
        }));
    }

    #[test]
    fn the_probe_leaves_nothing_behind() {
        let m = Memory::default();
        probe(&m);
        probe(&m);
        assert!(m.map.lock().unwrap().is_empty());
    }

    #[test]
    fn each_probe_writes_an_entry_of_its_own() {
        /// Remembers every key written, and never deletes.
        #[derive(Default)]
        struct Keeps(Mutex<Vec<String>>, Memory);
        impl Store for Keeps {
            fn set(&self, key: &str, value: &str) -> Result<(), String> {
                self.0.lock().unwrap().push(key.to_string());
                self.1.set(key, value)
            }
            fn get(&self, key: &str) -> Result<Option<String>, String> {
                self.1.get(key)
            }
            fn delete(&self, _: &str) -> Result<(), String> {
                Err("refused".into())
            }
        }
        let k = Keeps::default();
        probe(&k);
        probe(&k);
        let keys = k.0.lock().unwrap();
        assert_eq!(keys.len(), 2);
        assert_ne!(keys[0], keys[1]);
    }

    /// The real system keychain, which CI has none of. On macOS:
    /// `cargo test secrets::tests::the_system_keychain -- --ignored`.
    #[test]
    #[ignore]
    fn the_system_keychain_works_and_the_probe_leaves_nothing_behind() {
        assert!(probe(&Keychain));
        let key = "haruspex:probe:roundtrip";
        Keychain.set(key, "v").unwrap();
        assert_eq!(Keychain.get(key).unwrap(), Some("v".into()));
        Keychain.delete(key).unwrap();
        assert_eq!(Keychain.get(key).unwrap(), None);
    }

    #[test]
    fn the_encrypted_file_round_trips_and_holds_no_plaintext() {
        let dir = temp_dir("roundtrip");
        let f = EncryptedFile::new(&dir);
        assert_eq!(f.get("dav:a").unwrap(), None);
        f.set("dav:a", "hunter2").unwrap();
        f.set("mcp:b", "ghp_token").unwrap();
        assert_eq!(f.get("dav:a").unwrap(), Some("hunter2".into()));

        let raw = std::fs::read(dir.join(SECRETS_FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("hunter2"));
        assert!(!String::from_utf8_lossy(&raw).contains("dav:a"));

        // A fresh instance reads what the first wrote, with the same key.
        let again = EncryptedFile::new(&dir);
        assert_eq!(again.get("mcp:b").unwrap(), Some("ghp_token".into()));
        again.delete("dav:a").unwrap();
        assert_eq!(f.get("dav:a").unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_key_and_the_secrets_are_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        EncryptedFile::new(&dir).set("dav:a", "x").unwrap();
        for name in [KEY_FILE, SECRETS_FILE] {
            let mode = std::fs::metadata(dir.join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn a_file_encrypted_under_another_key_is_refused_not_misread() {
        let dir = temp_dir("wrongkey");
        EncryptedFile::new(&dir).set("dav:a", "x").unwrap();
        std::fs::write(dir.join(KEY_FILE), [7u8; 32]).unwrap();
        assert!(EncryptedFile::new(&dir).get("dav:a").is_err());
    }

    #[test]
    fn layered_prefers_the_keychain_and_still_finds_older_file_entries() {
        let dir = temp_dir("layered");
        let file = EncryptedFile::new(&dir);
        file.set("email:old", "from-file").unwrap();
        let s = Layered {
            keychain: Some(Memory::default()),
            file,
            session: None,
        };
        assert_eq!(s.get("email:old").unwrap(), Some("from-file".into()));
        s.set("email:old", "now-in-keychain").unwrap();
        assert_eq!(s.get("email:old").unwrap(), Some("now-in-keychain".into()));
        // The stale file copy went with the write.
        assert_eq!(s.file.get("email:old").unwrap(), None);
        s.delete("email:old").unwrap();
        assert_eq!(s.get("email:old").unwrap(), None);
    }

    #[test]
    fn layered_without_a_keychain_uses_the_file() {
        let dir = temp_dir("nokeychain");
        let s: Layered<Memory> = Layered {
            keychain: None,
            file: EncryptedFile::new(&dir),
            session: None,
        };
        assert!(probe(&s));
        s.set("brave:key", "k").unwrap();
        assert_eq!(s.file.get("brave:key").unwrap(), Some("k".into()));
    }

    #[test]
    fn only_known_namespaces_are_writable_from_the_webview() {
        for ok in [
            "email:3f2a-77b1",
            "dav:1",
            "mcp:srv:token",
            "apikey:k1",
            "proxy:network",
            "proxy:search",
            "brave:key",
            "comfy:key",
            "lemonade:key",
            "remote:token",
            "camera:c1",
            "peer:p1",
        ] {
            assert!(check_key(ok).is_ok(), "{ok}");
        }
        for bad in ["haruspex:probe", "email:", "dav:", "other:x", "emailx:a"] {
            assert!(check_key(bad).is_err(), "{bad}");
        }
        for unreadable in [
            "comfy:other",
            "lemonade:keys",
            "email:a",
            "dav:a",
            "mcp:s:t",
            "proxy:network",
            "brave:key",
            "camera:c1",
            "peer:p1",
        ] {
            let r = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(webview_get(unreadable.into()));
            assert!(r.is_err(), "{unreadable} was readable");
        }
        assert!(check_key("email:a\nb").is_err());
        assert!(check_key("email:../x").is_err());
        assert!(check_key("email:a/b").is_err());
        assert!(check_key("email:é").is_err());
        assert!(check_key(&format!("email:{}", "a".repeat(194))).is_ok());
        assert!(check_key(&format!("email:{}", "a".repeat(195))).is_err());
    }

    #[test]
    fn with_nowhere_to_write_a_secret_is_kept_for_the_session_only() {
        // A data folder that can't be written: a file where the folder
        // should be.
        let blocker = temp_dir("session-blocker");
        std::fs::create_dir_all(&blocker).unwrap();
        let dir = blocker.join("not-a-dir");
        std::fs::write(&dir, b"x").unwrap();
        static SESSION: OnceLock<Memory> = OnceLock::new();
        let session = SESSION.get_or_init(Memory::default);
        let s: Layered<Memory> = Layered {
            keychain: None,
            file: EncryptedFile::new(dir.join("secrets")),
            session: Some(session),
        };
        s.set("email:a", "pw").unwrap();
        assert_eq!(s.get("email:a").unwrap(), Some("pw".into()));
        assert_eq!(session.get("email:a").unwrap(), Some("pw".into()));
        s.delete("email:a").ok();
        assert_eq!(session.get("email:a").unwrap(), None);
        // Without the session tier the same write fails, which is what
        // [`available`] probes.
        let lasting: Layered<Memory> = Layered {
            keychain: None,
            file: EncryptedFile::new(dir.join("secrets")),
            session: None,
        };
        assert!(!probe(&lasting));
    }

    #[test]
    fn a_file_that_works_is_used_before_the_session() {
        let dir = temp_dir("session-not-needed");
        static SESSION: OnceLock<Memory> = OnceLock::new();
        let session = SESSION.get_or_init(Memory::default);
        let s: Layered<Memory> = Layered {
            keychain: None,
            file: EncryptedFile::new(&dir),
            session: Some(session),
        };
        s.set("dav:a", "x").unwrap();
        assert_eq!(session.get("dav:a").unwrap(), None);
        assert_eq!(
            EncryptedFile::new(&dir).get("dav:a").unwrap(),
            Some("x".into())
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn the_key_is_stored_bare_outside_windows_and_checked() {
        let p = Path::new("secrets.key");
        assert_eq!(wrap_key(&[7u8; KEY_LEN]).unwrap(), vec![7u8; KEY_LEN]);
        assert_eq!(
            unwrap_key(p, vec![7u8; KEY_LEN]).unwrap(),
            vec![7u8; KEY_LEN]
        );
        assert!(unwrap_key(p, vec![7u8; 31]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trips_and_a_bare_key_still_reads() {
        let key = [9u8; KEY_LEN];
        let wrapped = wrap_key(&key).unwrap();
        assert_ne!(wrapped.len(), KEY_LEN);
        let dir = temp_dir("dpapi");
        let p = dir.join(KEY_FILE);
        assert_eq!(unwrap_key(&p, wrapped).unwrap(), key.to_vec());
        // A key written before DPAPI wrapping is used, and rewritten wrapped.
        assert_eq!(unwrap_key(&p, key.to_vec()).unwrap(), key.to_vec());
        assert_ne!(std::fs::read(&p).unwrap().len(), KEY_LEN);
    }

    #[test]
    fn the_key_index_keeps_names_across_runs_and_skips_probes() {
        let dir = tempfile::tempdir().unwrap();
        let index = KeyIndex::new(dir.path());
        index.note("apikey:a", true);
        index.note("email:b", true);
        index.note("haruspex:probe:1-0", true);
        index.note("email:b", false);
        let again = KeyIndex::new(dir.path());
        assert_eq!(again.keys(), vec!["apikey:a".to_string()]);
        let text = std::fs::read_to_string(dir.path().join(INDEX_FILE)).unwrap();
        assert!(!text.contains("probe"));
    }

    #[test]
    fn the_secrets_file_lists_its_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file = EncryptedFile::new(dir.path());
        assert!(file.keys().unwrap().is_empty());
        file.set("mcp:x", "1").unwrap();
        file.set("dav:y", "2").unwrap();
        let mut keys = file.keys().unwrap();
        keys.sort();
        assert_eq!(keys, vec!["dav:y".to_string(), "mcp:x".to_string()]);
    }

    #[test]
    fn stores_opened_at_once_share_one_key_and_keep_every_secret() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..20 {
            let dir = dir.path().join(round.to_string());
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|s| {
                for i in 0..8 {
                    let (dir, start) = (&dir, &start);
                    s.spawn(move || {
                        start.wait();
                        EncryptedFile::new(dir)
                            .set(&format!("email:{i}"), "pw")
                            .unwrap();
                    });
                }
            });
            assert_eq!(EncryptedFile::new(&dir).keys().unwrap().len(), 8);
        }
    }

    /// A keychain that opened when the app started and is locked now.
    struct Locked;
    impl Store for Locked {
        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("locked".into())
        }
        fn get(&self, _: &str) -> Result<Option<String>, String> {
            Err("locked".into())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Err("locked".into())
        }
    }

    /// The store at one start of the app on `dir`.
    fn started<K: Store>(keychain: Option<K>, dir: &Path) -> Layered<K> {
        Layered {
            keychain,
            file: EncryptedFile::new(dir),
            session: None,
        }
    }

    #[test]
    fn a_change_made_while_the_keychain_was_locked_wins_once_it_opens() {
        let dir = tempfile::tempdir().unwrap();
        let s = started(Some(Memory::default()), dir.path());
        for key in ["apikey:changed", "apikey:deleted", "apikey:same"] {
            s.set(key, "old").unwrap();
        }
        let chain = s.keychain.unwrap();

        let s = started(None::<Memory>, dir.path());
        s.set("apikey:changed", "new").unwrap();
        s.delete("apikey:deleted").unwrap();
        assert!(probe(&s));

        // Before the keychain has caught up, and after.
        let s = started(Some(chain), dir.path());
        for caught_up in [false, true] {
            if caught_up {
                apply_pending(&s.file, s.keychain.as_ref().unwrap()).unwrap();
            }
            let value = |key| s.get(key).unwrap();
            assert_eq!(value("apikey:changed").as_deref(), Some("new"));
            assert_eq!(value("apikey:deleted"), None);
            assert_eq!(value("apikey:same").as_deref(), Some("old"));
            assert_eq!(s.file.keys().unwrap(), ["apikey:changed"]);
        }
        let chain = s.keychain.as_ref().unwrap();
        assert_eq!(chain.get("apikey:changed").unwrap().as_deref(), Some("new"));
        assert_eq!(chain.get("apikey:deleted").unwrap(), None);
        // Nothing is left to do, the probe's own entry included.
        assert_eq!(s.file.read().unwrap().len(), 1);
    }

    #[test]
    fn a_later_save_in_the_keychain_ends_a_pending_change() {
        let dir = tempfile::tempdir().unwrap();
        started(None::<Memory>, dir.path())
            .set("apikey:k", "while locked")
            .unwrap();
        let s = started(Some(Memory::default()), dir.path());
        s.set("apikey:k", "latest").unwrap();
        assert_eq!(s.get("apikey:k").unwrap().as_deref(), Some("latest"));
        assert_eq!(s.file.pending("apikey:k").unwrap(), None);
    }

    #[test]
    fn a_backup_is_told_when_a_saved_secret_cant_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let s = started(None::<Memory>, dir.path());
        s.set("apikey:here", "x").unwrap();
        s.delete("apikey:gone").unwrap();
        let read = |key| s.get_or_say_why(key);
        assert_eq!(read("apikey:here").unwrap().as_deref(), Some("x"));
        assert_eq!(read("apikey:gone").unwrap(), None);
        let err = read("apikey:in-keychain").unwrap_err();
        assert!(err.contains("isn't available"), "{err}");

        let s = started(Some(Locked), dir.path());
        assert_eq!(
            s.get_or_say_why("apikey:in-keychain").unwrap_err(),
            "locked"
        );
        // One removed from a keychain that works is only gone.
        let s = started(Some(Memory::default()), dir.path());
        assert_eq!(s.get_or_say_why("apikey:in-keychain").unwrap(), None);
    }

    #[test]
    fn secrets_are_all_set_or_put_back() {
        /// Refuses to save one name.
        struct Refuses(Memory);
        impl Store for Refuses {
            fn set(&self, key: &str, value: &str) -> Result<(), String> {
                if key == "c" {
                    return Err("refused".into());
                }
                self.0.set(key, value)
            }
            fn get(&self, key: &str) -> Result<Option<String>, String> {
                self.0.get(key)
            }
            fn delete(&self, key: &str) -> Result<(), String> {
                self.0.delete(key)
            }
        }
        let s = Refuses(Memory::default());
        s.set("a", "mine").unwrap();
        let backup = ["a", "b", "c"].map(|k| (k.to_string(), "backup".to_string()));
        assert!(set_all(&s, &backup.into()).is_err());
        assert_eq!(s.get("a").unwrap().as_deref(), Some("mine"));
        assert_eq!(s.get("b").unwrap(), None);
    }

    /// A store can keep a value and still report an error, as when a
    /// keychain takes it but an older copy in the file can't be cleared.
    #[test]
    fn a_secret_saved_with_an_error_is_put_back_too() {
        struct SavesAndFails(Memory);
        impl Store for SavesAndFails {
            fn set(&self, key: &str, value: &str) -> Result<(), String> {
                self.0.set(key, value)?;
                if key == "b" {
                    return Err("could not clear the older copy".into());
                }
                Ok(())
            }
            fn get(&self, key: &str) -> Result<Option<String>, String> {
                self.0.get(key)
            }
            fn delete(&self, key: &str) -> Result<(), String> {
                self.0.delete(key)
            }
        }
        let s = SavesAndFails(Memory::default());
        let backup = ["a", "b"].map(|k| (k.to_string(), "backup".to_string()));
        assert!(set_all(&s, &backup.into()).is_err());
        assert_eq!(s.get("a").unwrap(), None);
        assert_eq!(s.get("b").unwrap(), None);
    }
}
