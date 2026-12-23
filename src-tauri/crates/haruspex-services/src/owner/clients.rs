//! The owner's devices: who may use the owner API, and what each may do.
//!
//! A token is shown once, when its device is added, and only its SHA-256
//! hash is kept (`owner-clients.json` in the app data directory). A hash is
//! not a secret, so the file needs no keychain, and a lost token is replaced
//! rather than recovered.

#[cfg(test)]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hash_util::{hex, random_hex};
use crate::net_auth::token_matches;
use crate::sync_util::LockExt;
use crate::time_util::now_secs;

/// What a device may do. Checked on every operation, not only at connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Scope {
    /// List and read sessions, follow their events, see prompts.
    Read,
    /// Open and start sessions, send, steer and stop turns.
    Drive,
    /// Answer command approvals and the agent's questions. Also writing a
    /// job: a job's tools run without asking, so its steps are approved
    /// ahead.
    Approve,
    /// Read and change settings, secrets aside. Not offered by default for
    /// a new device.
    Settings,
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Read, Scope::Drive, Scope::Approve, Scope::Settings];
}

/// The scope an engine operation needs, or `None` for an operation that
/// doesn't exist.
pub fn required_scope(op_type: &str) -> Option<Scope> {
    Some(match op_type {
        "sessions.list"
        | "session.get"
        | "session.resync"
        | "session.readFile"
        | "chats.list"
        | "chats.search"
        | "chat.get"
        | "chat.resync"
        | "prompts.list"
        | "wsl.distros"
        | "jobs.types"
        | "jobs.list"
        | "jobs.get"
        | "runs.list"
        | "runs.get"
        | "runs.current"
        | "runs.resync"
        | "debug.tail"
        | "inference.queue"
        | "tasks.list"
        | "tasks.get"
        | "inference.server"
        | "models.list"
        | "app.mode"
        | "home.cards"
        | "notebooks.list"
        | "notebooks.get"
        | "notebooks.rows"
        | "notebooks.search"
        | "notebooks.card.history"
        | "notebooks.chat.get" => Scope::Read,
        "session.open"
        | "session.new"
        | "session.send"
        | "session.stop"
        | "session.compact"
        | "session.cancelShellWait"
        | "chat.new"
        | "chat.send"
        | "chat.stop"
        | "chat.continue"
        | "chat.retry"
        | "chat.rewind"
        | "jobs.duplicate"
        | "jobs.delete"
        | "jobs.run"
        | "run.cancel"
        | "runs.delete"
        | "tasks.cancel"
        | "chat.delete"
        | "chat.rename"
        | "chat.memory"
        | "chat.folder"
        | "session.close"
        | "session.delete"
        | "session.fork"
        | "session.rewind"
        | "session.rename"
        | "session.effort"
        | "session.model"
        | "session.stopBackground"
        | "models.probe"
        | "inference.start"
        | "inference.stop"
        | "imageEngine.stop"
        | "notebooks.create"
        | "notebooks.rename"
        | "notebooks.pin"
        | "notebooks.trash"
        | "notebooks.card.add"
        | "notebooks.card.update"
        | "notebooks.rows.apply"
        | "notebooks.card.delete"
        | "notebooks.card.rollback"
        | "notebooks.chat.send"
        | "notebooks.chat.stop" => Scope::Drive,
        "prompts.answer" | "jobs.create" | "jobs.update" => Scope::Approve,
        "settings.get" | "settings.patch" => Scope::Settings,
        _ => return None,
    })
}

/// A device as Settings shows it. Never carries the token or its hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnerClient {
    pub id: String,
    pub name: String,
    pub scopes: Vec<Scope>,
    /// Unix seconds.
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub last_seen: Option<i64>,
    /// The server user it belongs to (`db::users`). None on the desktop and
    /// on a server with no users.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_id: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    id: String,
    name: String,
    scopes: Vec<Scope>,
    created_at: i64,
    last_seen: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    /// Hex SHA-256 of the token.
    token_hash: String,
}

impl Stored {
    fn public(&self) -> OwnerClient {
        OwnerClient {
            id: self.id.clone(),
            name: self.name.clone(),
            scopes: self.scopes.clone(),
            created_at: self.created_at,
            last_seen: self.last_seen,
            user_id: self.user_id.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct File {
    version: u32,
    clients: Vec<Stored>,
}

/// How often a device's "last seen" reaches the disk. In memory it is exact.
const SEEN_SAVE_INTERVAL: Duration = Duration::from_secs(60);

/// Tokens start with this, so one pasted in a log or a chat is recognisable.
pub const TOKEN_PREFIX: &str = "hsx_";

pub struct Clients {
    /// None in tests that don't care about the disk.
    path: Option<PathBuf>,
    db: Option<crate::db::InstanceDb>,
    inner: Mutex<Inner>,
}

struct Inner {
    clients: Vec<Stored>,
    last_save: Instant,
    /// `last_seen` changed since the file was written.
    dirty: bool,
}

impl Inner {
    /// Where the device `token` belongs to is. Every stored hash is compared,
    /// in constant time, so how far a guess matched never shows in the timing.
    fn position(&self, token: &str) -> Option<usize> {
        let token = token.trim();
        if !token.starts_with(TOKEN_PREFIX) {
            return None;
        }
        let presented = hash(token);
        let mut found = None;
        for (i, c) in self.clients.iter().enumerate() {
            if token_matches(&c.token_hash, &presented) {
                found = Some(i);
            }
        }
        found
    }
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

impl Clients {
    /// Load from `path`, or start empty if there is no file yet. A file that
    /// can't be read is an error rather than an empty list: starting over
    /// would silently drop every device.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load(path: PathBuf) -> Result<Self, String> {
        let clients = match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice::<File>(&bytes)
                    .map_err(|e| format!("{}: {e}", path.display()))?
                    .clients
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self::with(Some(path), None, clients))
    }

    /// Load from SQLite `app_settings` (`owner_clients` section).
    pub fn load_from_db(db: crate::db::InstanceDb) -> Result<Self, String> {
        let clients = match haruspex_core::settings::get_section_value(
            &db,
            haruspex_core::settings::SettingsSection::OwnerClients,
        )? {
            Some(val) => {
                serde_json::from_value::<File>(val)
                    .map_err(|e| format!("owner_clients: {e}"))?
                    .clients
            }
            None => Vec::new(),
        };
        Ok(Self::with(None, Some(db), clients))
    }

    /// A device list kept only in memory, for tests here and in the app.
    #[cfg(any(test, feature = "test-util"))]
    pub fn in_memory() -> Self {
        Self::with(None, None, Vec::new())
    }

    fn with(
        path: Option<PathBuf>,
        db: Option<crate::db::InstanceDb>,
        clients: Vec<Stored>,
    ) -> Self {
        Clients {
            path,
            db,
            inner: Mutex::new(Inner {
                clients,
                last_save: Instant::now(),
                dirty: false,
            }),
        }
    }

    fn save(&self, inner: &mut Inner) -> Result<(), String> {
        inner.last_save = Instant::now();
        inner.dirty = false;
        let payload = File {
            version: 1,
            clients: inner.clients.clone(),
        };
        if let Some(db) = &self.db {
            return haruspex_core::settings::save_typed(
                db,
                haruspex_core::settings::SettingsSection::OwnerClients,
                &payload,
            );
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        let body = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
        crate::file_util::write_private_atomic(path, &body)
    }

    pub fn list(&self) -> Vec<OwnerClient> {
        let inner = self.inner.lock_or_recover();
        inner.clients.iter().map(Stored::public).collect()
    }

    /// Add a device, belonging to `user_id` on a server with users. The
    /// token is returned here and nowhere else, ever.
    pub fn create(
        &self,
        name: &str,
        scopes: &[Scope],
        user_id: Option<&str>,
    ) -> Result<(OwnerClient, String), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("give the device a name".into());
        }
        if name.chars().count() > 60 {
            return Err("a device name is at most 60 characters".into());
        }
        if scopes.is_empty() {
            return Err("a device needs at least one permission".into());
        }
        let mut scopes: Vec<Scope> = Scope::ALL
            .into_iter()
            .filter(|s| scopes.contains(s))
            .collect();
        scopes.dedup();
        let token = format!("{TOKEN_PREFIX}{}", random_hex(32)?);
        let stored = Stored {
            id: random_hex(8)?,
            name: name.to_string(),
            scopes,
            created_at: now_secs(),
            last_seen: None,
            user_id: user_id.map(String::from),
            token_hash: hash(&token),
        };
        let client = stored.public();
        let mut inner = self.inner.lock_or_recover();
        inner.clients.push(stored);
        self.save(&mut inner)?;
        Ok((client, token))
    }

    /// Give a device a new token (to pair a browser with it again); the old
    /// one stops working at once.
    pub fn rotate(&self, id: &str) -> Result<(OwnerClient, String), String> {
        let token = format!("{TOKEN_PREFIX}{}", random_hex(32)?);
        let mut inner = self.inner.lock_or_recover();
        let c = inner
            .clients
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("no such device")?;
        c.token_hash = hash(&token);
        let client = c.public();
        haruspex_core::access::changed();
        self.save(&mut inner)?;
        Ok((client, token))
    }

    /// Remove a device; its token stops working at once.
    pub fn revoke(&self, id: &str) -> Result<bool, String> {
        let mut inner = self.inner.lock_or_recover();
        let before = inner.clients.len();
        inner.clients.retain(|c| c.id != id);
        let removed = inner.clients.len() != before;
        if removed {
            haruspex_core::access::changed();
            self.save(&mut inner)?;
        }
        Ok(removed)
    }

    /// Give every device that belongs to nobody to `user_id`: a server's
    /// first admin gets the devices paired before it had users. How many.
    pub fn bind_unowned(&self, user_id: &str) -> Result<usize, String> {
        let mut inner = self.inner.lock_or_recover();
        let mut bound = 0;
        for c in inner.clients.iter_mut().filter(|c| c.user_id.is_none()) {
            c.user_id = Some(user_id.to_string());
            bound += 1;
        }
        if bound > 0 {
            haruspex_core::access::changed();
            self.save(&mut inner)?;
        }
        Ok(bound)
    }

    /// Remove every device of a user who is gone. How many.
    pub fn revoke_user(&self, user_id: &str) -> Result<usize, String> {
        let mut inner = self.inner.lock_or_recover();
        let before = inner.clients.len();
        inner
            .clients
            .retain(|c| c.user_id.as_deref() != Some(user_id));
        let removed = before - inner.clients.len();
        if removed > 0 {
            haruspex_core::access::changed();
            self.save(&mut inner)?;
        }
        Ok(removed)
    }

    /// The device a token belongs to, noting that it was seen.
    pub fn authenticate(&self, token: &str) -> Option<OwnerClient> {
        let mut inner = self.inner.lock_or_recover();
        let i = inner.position(token)?;
        inner.clients[i].last_seen = Some(now_secs());
        inner.dirty = true;
        if inner.last_save.elapsed() >= SEEN_SAVE_INTERVAL {
            let _ = self.save(&mut inner);
        }
        Some(inner.clients[i].public())
    }

    /// [`Self::authenticate`] without noting it: for a stream that stays
    /// open, which nobody may be looking at.
    pub fn still_valid(&self, token: &str) -> Option<OwnerClient> {
        let inner = self.inner.lock_or_recover();
        inner.position(token).map(|i| inner.clients[i].public())
    }

    /// Write any `last_seen` not yet on disk (the server is stopping).
    pub fn flush(&self) {
        let mut inner = self.inner.lock_or_recover();
        if inner.dirty {
            let _ = self.save(&mut inner);
        }
    }

    #[cfg(test)]
    fn stored_hashes(&self) -> HashMap<String, String> {
        let inner = self.inner.lock_or_recover();
        inner
            .clients
            .iter()
            .map(|c| (c.id.clone(), c.token_hash.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_device_authenticates_with_its_token() {
        let clients = Clients::in_memory();
        let (client, token) = clients.create("Phone", &Scope::ALL, None).unwrap();
        assert!(token.starts_with(TOKEN_PREFIX));
        let seen = clients.authenticate(&token).unwrap();
        assert_eq!(seen.id, client.id);
        assert!(seen.last_seen.is_some());
    }

    #[test]
    fn a_wrong_or_revoked_token_does_not() {
        let clients = Clients::in_memory();
        let (client, token) = clients.create("Phone", &[Scope::Read], None).unwrap();
        assert!(clients.authenticate("hsx_00").is_none());
        assert!(clients.authenticate("").is_none());
        assert!(clients.revoke(&client.id).unwrap());
        assert!(clients.authenticate(&token).is_none());
        assert!(!clients.revoke(&client.id).unwrap());
    }

    #[test]
    fn a_new_token_replaces_the_old_one() {
        let clients = Clients::in_memory();
        let (client, old) = clients.create("Phone", &Scope::ALL, None).unwrap();
        let (_, new) = clients.rotate(&client.id).unwrap();
        assert!(clients.authenticate(&old).is_none());
        assert_eq!(clients.authenticate(&new).unwrap().id, client.id);
        assert!(clients.rotate("nope").is_err());
    }

    #[test]
    fn the_first_admin_gets_the_unowned_devices_and_a_gone_user_loses_theirs() {
        let clients = Clients::in_memory();
        let (old, _) = clients.create("Old phone", &Scope::ALL, None).unwrap();
        let (bob, bob_token) = clients
            .create("Bob's", &[Scope::Read], Some("bob"))
            .unwrap();
        assert_eq!(bob.user_id.as_deref(), Some("bob"));
        assert_eq!(clients.bind_unowned("ann").unwrap(), 1);
        assert_eq!(clients.bind_unowned("ann").unwrap(), 0);
        let owners: Vec<_> = clients
            .list()
            .into_iter()
            .map(|c| (c.id, c.user_id))
            .collect();
        assert!(owners.contains(&(old.id, Some("ann".into()))));
        assert_eq!(clients.revoke_user("bob").unwrap(), 1);
        assert!(clients.authenticate(&bob_token).is_none());
        assert_eq!(clients.list().len(), 1);
    }

    #[test]
    fn two_devices_have_their_own_tokens() {
        let clients = Clients::in_memory();
        let (a, ta) = clients.create("Laptop", &[Scope::Read], None).unwrap();
        let (b, tb) = clients.create("Phone", &[Scope::Drive], None).unwrap();
        assert_ne!(ta, tb);
        assert_eq!(clients.authenticate(&ta).unwrap().id, a.id);
        assert_eq!(clients.authenticate(&tb).unwrap().id, b.id);
    }

    #[test]
    fn the_file_holds_hashes_not_tokens() {
        let dir = crate::test_util::temp_dir("owner_clients");
        let path = dir.join("owner-clients.json");
        let clients = Clients::load(path.clone()).unwrap();
        let (client, token) = clients.create("Phone", &Scope::ALL, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token));
        assert!(text.contains(&clients.stored_hashes()[&client.id]));
        // And a reload knows the device.
        let again = Clients::load(path).unwrap();
        assert_eq!(again.authenticate(&token).unwrap().id, client.id);
    }

    #[test]
    fn a_device_needs_a_name_and_a_permission() {
        let clients = Clients::in_memory();
        assert!(clients.create("  ", &Scope::ALL, None).is_err());
        assert!(clients.create("Phone", &[], None).is_err());
        let (c, _) = clients
            .create("Phone", &[Scope::Approve, Scope::Read, Scope::Read], None)
            .unwrap();
        assert_eq!(c.scopes, vec![Scope::Read, Scope::Approve]);
    }

    #[test]
    fn each_operation_needs_its_scope() {
        assert_eq!(required_scope("session.get"), Some(Scope::Read));
        assert_eq!(required_scope("session.readFile"), Some(Scope::Read));
        assert_eq!(required_scope("chat.get"), Some(Scope::Read));
        assert_eq!(required_scope("chat.send"), Some(Scope::Drive));
        assert_eq!(required_scope("wsl.distros"), Some(Scope::Read));
        assert_eq!(required_scope("session.send"), Some(Scope::Drive));
        assert_eq!(required_scope("session.compact"), Some(Scope::Drive));
        assert_eq!(required_scope("prompts.answer"), Some(Scope::Approve));
        assert_eq!(required_scope("jobs.list"), Some(Scope::Read));
        assert_eq!(required_scope("runs.current"), Some(Scope::Read));
        assert_eq!(required_scope("jobs.run"), Some(Scope::Drive));
        assert_eq!(required_scope("run.cancel"), Some(Scope::Drive));
        assert_eq!(required_scope("jobs.create"), Some(Scope::Approve));
        assert_eq!(required_scope("jobs.update"), Some(Scope::Approve));
        assert_eq!(required_scope("settings.get"), Some(Scope::Settings));
        assert_eq!(required_scope("debug.tail"), Some(Scope::Read));
        assert_eq!(required_scope("inference.queue"), Some(Scope::Read));
        assert_eq!(required_scope("tasks.list"), Some(Scope::Read));
        assert_eq!(required_scope("tasks.cancel"), Some(Scope::Drive));
        assert_eq!(required_scope("models.list"), Some(Scope::Read));
        assert_eq!(required_scope("app.mode"), Some(Scope::Read));
        assert_eq!(required_scope("home.cards"), Some(Scope::Read));
        assert_eq!(required_scope("notebooks.get"), Some(Scope::Read));
        assert_eq!(required_scope("notebooks.rows.apply"), Some(Scope::Drive));
        assert_eq!(required_scope("notebooks.rename"), Some(Scope::Drive));
        assert_eq!(required_scope("notebooks.pin"), Some(Scope::Drive));
        assert_eq!(required_scope("notebooks.trash"), Some(Scope::Drive));
        assert_eq!(required_scope("models.probe"), Some(Scope::Drive));
        assert_eq!(required_scope("tasks.get"), Some(Scope::Read));
        assert_eq!(required_scope("inference.server"), Some(Scope::Read));
        assert_eq!(required_scope("inference.start"), Some(Scope::Drive));
        assert_eq!(required_scope("imageEngine.stop"), Some(Scope::Drive));
        assert_eq!(required_scope("session.delete"), Some(Scope::Drive));
        assert_eq!(required_scope("chat.folder"), Some(Scope::Drive));
        assert_eq!(required_scope("chat.rewind"), Some(Scope::Drive));
        assert_eq!(required_scope("settings.patch"), Some(Scope::Settings));
        assert_eq!(required_scope("session.explode"), None);
    }
}
