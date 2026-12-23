//! `haruspex-server export-user` and `import-user`: one person's data in a
//! `.tar.gz`, to move them to another server (#1782).
//!
//! The archive holds, in this order:
//!
//! 1. `manifest.json`: the format, `kind: "user"`, the app and schema
//!    versions, and who they were (name, admin).
//! 2. `secrets.enc`, when a passphrase was given: their saved secrets
//!    (`u:<id>:…`), sealed as a backup's are, with the prefix taken off so
//!    an import can put them under the new id.
//! 3. `user/`: their folder, `users/<id>/`, with `haruspex.db` as a
//!    consistent copy and what a backup leaves out left out.
//!
//! An export runs while the server does. An import needs the server
//! stopped (it takes the lock and adds a user), gives them a new id and a
//! password, and makes them a user with no shell and no extra folders: the
//! logins and folders of the server they came from mean nothing here.
//! Their workspace folder (`--workspaces`/<name>) holds plain files and
//! isn't in the archive; copy it over yourself.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use haruspex_core::db::schema::SCHEMA_VERSION;
use haruspex_core::user_files::{user_dir, USER_DB};
use serde::{Deserialize, Serialize};

use crate::db::InstanceDb;
use crate::owner::users::Users;

use crate::backup::{
    append_bytes, entry_name, left_out, lock, open_archive, open_sealed, seal, snapshot_db,
    with_suffix, Stop, DATABASE, MANIFEST, SECRETS,
};

/// The archive layout this build writes and reads.
const FORMAT: u32 = 1;

/// What a manifest says the archive is: one user, not a whole instance.
pub(crate) const KIND: &str = "user";

/// The folder in the archive their `users/<id>/` goes in.
const USER: &str = "user";

#[derive(Debug, Serialize, Deserialize)]
pub struct UserManifest {
    pub format: u32,
    pub kind: String,
    pub app_version: String,
    pub schema_version: i64,
    pub created_at: String,
    /// Who they were on the server they left.
    pub name: String,
    pub admin: bool,
    /// How many secrets `secrets.enc` holds; none when it isn't there.
    pub secrets: Option<usize>,
}

pub struct ExportReport {
    pub manifest: UserManifest,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct ImportReport {
    pub name: String,
    pub admin: bool,
    pub secrets: Option<usize>,
}

/// Write user `name`'s data in `data` to `file`. `secrets` are theirs
/// already read, prefix and all (`None`: left out). Works while the server
/// runs: their database goes in as a consistent copy.
pub fn export(
    data: &Path,
    name: &str,
    file: &Path,
    secrets: Option<(&BTreeMap<String, String>, &str)>,
) -> Result<ExportReport, String> {
    export_user(data, &user_named(data, name)?, file, secrets)
}

/// [`export`], for a user already looked up: the backup job's, whose server
/// has its database open.
pub fn export_user(
    data: &Path,
    user: &crate::db::User,
    file: &Path,
    secrets: Option<(&BTreeMap<String, String>, &str)>,
) -> Result<ExportReport, String> {
    export_user_until(data, user, file, secrets, &Stop::never())
}

/// [`export_user`], ending early once `stop` stops.
pub fn export_user_until(
    data: &Path,
    user: &crate::db::User,
    file: &Path,
    secrets: Option<(&BTreeMap<String, String>, &str)>,
    stop: &Stop,
) -> Result<ExportReport, String> {
    let sink = Box::new(super::FileSink::create(file)?);
    let scratch = with_suffix(file, ".db.partial");
    let (manifest, bytes) = export_user_into(data, user, sink, &scratch, secrets, None, stop)?;
    Ok(ExportReport { manifest, bytes })
}

/// User `user`'s data written into `sink`, committed when it is whole, as
/// [`super::backup_into`] does for the instance. Its manifest and size.
pub fn export_user_into(
    data: &Path,
    user: &crate::db::User,
    sink: Box<dyn super::Sink>,
    scratch: &Path,
    secrets: Option<(&BTreeMap<String, String>, &str)>,
    own_run: Option<i64>,
    stop: &Stop,
) -> Result<(UserManifest, u64), String> {
    let folder = user_dir(data, &user.id)?;
    let db_path = folder.join(USER_DB);
    if !db_path.is_file() {
        return Err(format!(
            "{} has no data of their own yet: the server gives it them at its next start.",
            user.name
        ));
    }
    let result = (|| {
        stop.check()?;
        let schema_version = snapshot_db(&db_path, scratch, own_run)?;
        stop.check()?;
        let sealed = match secrets {
            Some((all, passphrase)) => {
                let theirs = unprefixed(all, &user.id);
                Some((seal(&theirs, passphrase)?, theirs.len()))
            }
            None => None,
        };
        let manifest = UserManifest {
            format: FORMAT,
            kind: KIND.into(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version,
            created_at: chrono::Local::now().to_rfc3339(),
            name: user.name.clone(),
            admin: user.admin,
            secrets: sealed.as_ref().map(|(_, n)| *n),
        };
        let gz = flate2::write::GzEncoder::new(stop.guard(sink), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        tar.follow_symlinks(false);
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        append_bytes(&mut tar, MANIFEST, &json)?;
        if let Some((bytes, _)) = &sealed {
            append_bytes(&mut tar, SECRETS, bytes)?;
        }
        tar.append_path_with_name(scratch, format!("{USER}/{DATABASE}"))
            .map_err(|e| format!("Can't add the database: {e}"))?;
        let mut items: Vec<_> = std::fs::read_dir(&folder)
            .map_err(|e| format!("Can't read {}: {e}", folder.display()))?
            .flatten()
            .collect();
        items.sort_by_key(|e| e.file_name());
        for item in items {
            let item_name = item.file_name().to_string_lossy().into_owned();
            if left_out(&item_name, false) {
                continue;
            }
            let path = item.path();
            let in_archive = format!("{USER}/{item_name}");
            super::tree::append(&mut tar, &in_archive, &path)?;
        }
        let sink = super::finish(tar)?;
        stop.check()?;
        let bytes = sink.commit()?;
        Ok((manifest, bytes))
    })()
    .map_err(|e| stop.explain(e));
    let _ = std::fs::remove_file(scratch);
    result
}

/// The id of user `name` in `data`, for reading their secrets before
/// [`export`].
pub fn user_id(data: &Path, name: &str) -> Result<String, String> {
    Ok(user_named(data, name)?.id)
}

fn user_named(data: &Path, name: &str) -> Result<crate::db::User, String> {
    let db = InstanceDb::open(&data.join(DATABASE))
        .map_err(|e| format!("Can't open the database in {}: {e}", data.display()))?;
    Users::new(db)
        .by_name(name)
        .ok_or_else(|| format!("There is no user called {name}."))
}

/// Add the user `file` holds to the stopped server in `data`, as `name`
/// (the archive's when `None`) with `password`, an admin if `admin`.
/// `passphrase` opens their secrets; without it they're left out. The
/// archive is read through before anything changes, and when the data can't
/// be unpacked or the secrets saved, the new user is taken away again.
pub fn import(
    data: &Path,
    file: &Path,
    name: Option<&str>,
    password: impl FnOnce(&str) -> Result<String, String>,
    admin: bool,
    passphrase: Option<&str>,
) -> Result<ImportReport, String> {
    import_with(data, file, name, password, admin, passphrase, |secrets| {
        crate::secrets::init(data.to_path_buf());
        crate::secrets::import_all(secrets)
    })
}

/// [`import`], with `save` to put their secrets, prefix and all, in the
/// store: all of them or none.
fn import_with(
    data: &Path,
    file: &Path,
    name: Option<&str>,
    password: impl FnOnce(&str) -> Result<String, String>,
    admin: bool,
    passphrase: Option<&str>,
    save: impl FnOnce(&BTreeMap<String, String>) -> Result<usize, String>,
) -> Result<ImportReport, String> {
    let _held = lock(data)?;
    let db = InstanceDb::open(&data.join(DATABASE))
        .map_err(|e| format!("Can't open the database in {}: {e}", data.display()))?;
    let users = Users::new(db);
    if !users.any() {
        return Err(
            "This server has no users yet: add its admin with add-user first, so the data \
             already here stays theirs."
                .into(),
        );
    }

    let (manifest, secrets) = read_head(file, passphrase)?;
    let name = name.unwrap_or(&manifest.name).trim().to_string();
    if users.by_name(&name).is_some() {
        return Err(format!(
            "There is already a user called {name}: give the import another with --name."
        ));
    }
    let secrets = match (manifest.secrets, passphrase, secrets) {
        (Some(_), Some(_), s) => s,
        (Some(_), None, _) => {
            log::warn!("[import] no passphrase: their saved secrets are left out");
            None
        }
        (None, ..) => None,
    };

    let pass = password(&name)?;
    let user = users.add(&name, &pass, admin)?;
    let folder = user_dir(data, &user.id)?;
    let ours = !folder.exists();
    let added = unpack(file, passphrase, &folder).and_then(|()| {
        secrets
            .as_ref()
            .map(|s| save(&prefixed(s, &user.id)))
            .transpose()
    });
    let imported = match added {
        Ok(imported) => imported,
        Err(e) => {
            let folder = if ours && folder.exists() {
                std::fs::remove_dir_all(&folder)
                    .map_err(|e| format!("Can't delete {}: {e}", folder.display()))
            } else {
                Ok(())
            };
            return Err(match users.remove(&user.id).and(folder) {
                Ok(()) => format!("{e}. Nothing was added."),
                Err(left) => format!("{e}. {name} could not be taken away again: {left}"),
            });
        }
    };
    Ok(ImportReport {
        name: user.name,
        admin: user.admin,
        secrets: imported,
    })
}

/// The manifest, checked, and the secrets when `passphrase` opens them.
fn read_head(
    file: &Path,
    passphrase: Option<&str>,
) -> Result<(UserManifest, Option<BTreeMap<String, String>>), String> {
    let mut manifest: Option<UserManifest> = None;
    let mut secrets = None;
    let mut archive = open_archive(file, passphrase)?;
    for entry in archive
        .entries()
        .map_err(|e| format!("Can't read {}: {e}", file.display()))?
    {
        let mut entry = entry.map_err(|e| format!("Can't read {}: {e}", file.display()))?;
        match entry_name(&entry)?.as_str() {
            MANIFEST => {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                manifest = serde_json::from_slice(&bytes).ok();
                if manifest.is_none() {
                    return Err("This isn't a user exported by haruspex-server.".into());
                }
            }
            SECRETS => {
                if let Some(p) = passphrase {
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    secrets = Some(open_sealed(&bytes, p).map_err(|_| {
                        "Wrong passphrase, or the secrets in the export are damaged.".to_string()
                    })?);
                }
            }
            _ => break,
        }
    }
    let manifest = manifest.ok_or("This isn't a user exported by haruspex-server.")?;
    if manifest.kind != KIND {
        return Err("This isn't a user exported by haruspex-server.".into());
    }
    if manifest.format > FORMAT {
        return Err(format!(
            "This export was made by a newer haruspex-server (format {}). Import it with that \
             version.",
            manifest.format
        ));
    }
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(format!(
            "This user's data is from a newer Haruspex (schema {}; this one knows up to \
             {SCHEMA_VERSION}). Import it with that version.",
            manifest.schema_version
        ));
    }
    Ok((manifest, secrets))
}

/// Unpack the archive's `user/` into `folder`, which must not exist yet.
fn unpack(file: &Path, passphrase: Option<&str>, folder: &Path) -> Result<(), String> {
    if folder.exists() {
        return Err(format!("{} is there already", folder.display()));
    }
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
    let mut archive = open_archive(file, passphrase)?;
    let mut database = false;
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| format!("Can't read {}: {e}", file.display()))?;
        let name = entry_name(&entry)?;
        if name == MANIFEST || name == SECRETS {
            continue;
        }
        let Some(rest) = name.strip_prefix(&format!("{USER}/")) else {
            if name == USER {
                continue;
            }
            return Err(format!("The export holds {name:?}, outside its user"));
        };
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            log::warn!("[import] skipped link {name}");
            continue;
        }
        database |= rest == USER_DB;
        let dest = folder.join(rest);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Can't create {}: {e}", parent.display()))?;
        }
        entry
            .unpack(&dest)
            .map_err(|e| format!("Can't import {name}: {e}"))?;
    }
    if !database {
        return Err("The export has no database".into());
    }
    Ok(())
}

/// User `id`'s secrets in `all`, without their `u:<id>:` prefix.
fn unprefixed(all: &BTreeMap<String, String>, id: &str) -> BTreeMap<String, String> {
    let prefix = format!("u:{id}:");
    all.iter()
        .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|k| (k.to_string(), v.clone())))
        .collect()
}

/// `secrets` under user `id`'s prefix.
fn prefixed(secrets: &BTreeMap<String, String>, id: &str) -> BTreeMap<String, String> {
    secrets
        .iter()
        .map(|(k, v)| (format!("u:{id}:{k}"), v.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_user(data: &Path, name: &str, admin: bool) -> String {
        let db = InstanceDb::open(&data.join(DATABASE)).unwrap();
        Users::new(db)
            .add(name, "a long password", admin)
            .unwrap()
            .id
    }

    /// A user's folder, made as the server makes it, with a chat in their
    /// own database and a picture.
    fn give_data(data: &Path, id: &str) {
        let folder = user_dir(data, id).unwrap();
        std::fs::create_dir_all(folder.join("images")).unwrap();
        std::fs::write(folder.join("images/a.png"), b"png").unwrap();
        std::fs::create_dir_all(folder.join("notebook_work")).unwrap();
        std::fs::write(folder.join("notebook_work/scratch"), b"x").unwrap();
        let conn = rusqlite::Connection::open(folder.join(USER_DB)).unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (title TEXT); INSERT INTO chats VALUES ('mine');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    #[test]
    fn a_user_moves_to_another_server_with_a_new_id() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        add_user(from.path(), "ann", true);
        let bob = add_user(from.path(), "bob", false);
        give_data(from.path(), &bob);
        let file = from.path().join("bob.tar.gz");

        let all: BTreeMap<String, String> = [
            (format!("u:{bob}:email:e1"), "bob's".to_string()),
            (
                "u:someone-else:email:e1".to_string(),
                "not bob's".to_string(),
            ),
            ("apikey:x".to_string(), "the server's".to_string()),
        ]
        .into();
        let r = export(from.path(), "Bob", &file, Some((&all, "pass phrase"))).unwrap();
        assert_eq!(r.manifest.name, "bob");
        assert_eq!(r.manifest.secrets, Some(1));

        // With nobody there yet, the import is refused.
        let refused = import(to.path(), &file, None, |_| Ok("x".into()), false, None);
        assert!(refused.unwrap_err().contains("no users yet"));

        add_user(to.path(), "cat", true);
        let (manifest, secrets) = read_head(&file, Some("pass phrase")).unwrap();
        assert_eq!(manifest.kind, "user");
        assert_eq!(
            secrets.unwrap(),
            BTreeMap::from([("email:e1".to_string(), "bob's".to_string())])
        );
        assert!(read_head(&file, Some("wrong")).is_err());

        let asked = std::cell::Cell::new(String::new());
        let report = import(
            to.path(),
            &file,
            None,
            |who| {
                asked.set(who.to_string());
                Ok("bob's new password".into())
            },
            false,
            None,
        )
        .unwrap();
        assert_eq!((report.name.as_str(), report.admin), ("bob", false));
        assert_eq!(asked.take(), "bob");
        assert_eq!(report.secrets, None, "no passphrase, no secrets");

        let db = InstanceDb::open(&to.path().join(DATABASE)).unwrap();
        let new = Users::new(db).by_name("bob").unwrap();
        assert_ne!(new.id, bob);
        let folder = user_dir(to.path(), &new.id).unwrap();
        assert_eq!(std::fs::read(folder.join("images/a.png")).unwrap(), b"png");
        assert!(!folder.join("notebook_work").exists());
        let conn = rusqlite::Connection::open(folder.join(USER_DB)).unwrap();
        let title: String = conn
            .query_row("SELECT title FROM chats", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "mine");

        // A second import of the same person needs another name.
        let again = import(to.path(), &file, None, |_| Ok("x".into()), false, None);
        assert!(again.unwrap_err().contains("--name"));
    }

    #[test]
    fn a_user_whose_secrets_cant_be_saved_is_taken_away_again() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let bob = add_user(from.path(), "bob", false);
        give_data(from.path(), &bob);
        let file = from.path().join("bob.tar.gz");
        let all = BTreeMap::from([(format!("u:{bob}:email:e1"), "bob's".to_string())]);
        export(from.path(), "bob", &file, Some((&all, "pass phrase"))).unwrap();
        let cat = add_user(to.path(), "cat", true);
        give_data(to.path(), &cat);

        type Save<'a> = &'a dyn Fn(&BTreeMap<String, String>) -> Result<usize, String>;
        let import_bob = |save: Save| {
            import_with(
                to.path(),
                &file,
                None,
                |_| Ok("bob's new password".into()),
                false,
                Some("pass phrase"),
                save,
            )
        };
        let folders = || {
            let mut names: Vec<String> = std::fs::read_dir(to.path().join("users"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };

        let err = import_bob(&|_| Err("the keychain is locked".into())).unwrap_err();
        assert!(err.contains("the keychain is locked"), "{err}");
        assert!(err.contains("Nothing was added"), "{err}");
        // Only who was there before, with their data.
        assert_eq!(folders(), std::slice::from_ref(&cat));
        assert!(user_dir(to.path(), &cat)
            .unwrap()
            .join("images/a.png")
            .is_file());

        // The name is free for a second try.
        let report = import_bob(&|secrets| Ok(secrets.len())).unwrap();
        assert_eq!((report.name.as_str(), report.secrets), ("bob", Some(1)));
        assert_eq!(folders().len(), 2);
    }

    #[test]
    fn secrets_take_the_new_id() {
        let old = "0f4e2c8a-1b3d-4e5f-8a9b-0c1d2e3f4a5b";
        let all = BTreeMap::from([
            (format!("u:{old}:dav:d1"), "v".to_string()),
            ("dav:d1".to_string(), "instance".to_string()),
        ]);
        let theirs = unprefixed(&all, old);
        assert_eq!(theirs, BTreeMap::from([("dav:d1".into(), "v".into())]));
        assert_eq!(
            prefixed(&theirs, "new-id"),
            BTreeMap::from([("u:new-id:dav:d1".into(), "v".into())])
        );
    }

    #[test]
    fn a_whole_backup_or_another_file_is_not_a_user() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.tar.gz");
        let out = std::fs::File::create(&file).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            out,
            flate2::Compression::default(),
        ));
        append_bytes(&mut tar, MANIFEST, br#"{"format":1,"items":[]}"#).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        assert!(read_head(&file, None).unwrap_err().contains("isn't a user"));
    }
}
