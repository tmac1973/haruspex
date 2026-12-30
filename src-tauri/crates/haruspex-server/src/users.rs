//! `haruspex-server add-user`, `reset-password` and `users`: the people who
//! sign in to this server (`haruspex-services`' `owner::users`). Each takes
//! the server's lock, so the server is stopped: its device list lives in
//! memory while it runs, and the first user takes the devices over.

use std::path::Path;

use haruspex_services::db::InstanceDb;
use haruspex_services::owner::clients::Clients;
use haruspex_services::owner::users::Users;

use crate::backup::{lock, prompt_hidden, DataLock, DATABASE};

fn open(data: &Path) -> Result<(DataLock, InstanceDb), String> {
    let held = lock(data)?;
    let db = InstanceDb::open(&data.join(DATABASE))
        .map_err(|e| format!("Can't open the database in {}: {e}", data.display()))?;
    Ok((held, db))
}

/// The password from `file`, `$HARUSPEX_PASSWORD`, or asked for twice.
pub(crate) fn password(file: Option<&Path>, who: &str) -> Result<String, String> {
    if let Some(path) = file {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
        return Ok(text.trim_end_matches(['\n', '\r']).to_string());
    }
    if let Ok(p) = std::env::var("HARUSPEX_PASSWORD") {
        return Ok(p);
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Err("Give the password with --password-file or $HARUSPEX_PASSWORD.".into());
    }
    let first = prompt_hidden(&format!("Password for {who}: "))?;
    if prompt_hidden("Again: ")? != first {
        return Err("The passwords don't match.".into());
    }
    Ok(first)
}

/// Add a user. The first one becomes an admin and gets every device paired
/// before it. What happened, to print.
pub fn add(data: &Path, name: &str, admin: bool, file: Option<&Path>) -> Result<String, String> {
    let (_held, db) = open(data)?;
    let users = Users::new(db.clone());
    if users.by_name(name).is_some() {
        return Err(format!("There is already a user called {name}."));
    }
    let first = !users.any();
    let pass = password(file, name)?;
    let user = users.add(name, &pass, admin)?;
    let mut said = format!(
        "Added {}{}.",
        user.name,
        if user.admin { ", an admin" } else { "" }
    );
    if first {
        let clients = Clients::load_from_db(db)?;
        let bound = clients.bind_unowned(&user.id)?;
        if bound > 0 {
            said.push_str(&format!(" The {bound} paired devices are theirs now."));
        }
        said.push_str(
            " This server has users now: everyone signs in with a name and password, \
             and trusted computers get nothing without signing in.",
        );
    }
    Ok(said)
}

/// Give a user a new password, signing out their browsers.
pub fn reset_password(data: &Path, name: &str, file: Option<&Path>) -> Result<String, String> {
    let (_held, db) = open(data)?;
    let users = Users::new(db);
    let user = users
        .by_name(name)
        .ok_or_else(|| format!("There is no user called {name}."))?;
    let pass = password(file, &user.name)?;
    users.set_password(&user.id, &pass)?;
    Ok(format!(
        "{} has a new password. Their browsers are signed out.",
        user.name
    ))
}

/// Let a user deploy to App Toolchest, or not any more. Their apps are the
/// admins' then; the server ends what is left of their access when it runs.
pub fn set_deploy(data: &Path, name: &str, may_deploy: bool) -> Result<String, String> {
    let (_held, db) = open(data)?;
    let user = Users::new(db.clone())
        .by_name(name)
        .ok_or_else(|| format!("There is no user called {name}."))?;
    if user.admin {
        return Err(format!("{} is an admin, and admins may deploy.", user.name));
    }
    let patch = haruspex_core::db::UserPatch {
        may_deploy: Some(may_deploy),
        ..Default::default()
    };
    let user = db.update_user(&user.id, &patch)?;
    Ok(match may_deploy {
        true => format!("{} may deploy to App Toolchest.", user.name),
        false => format!(
            "{} may not deploy to App Toolchest. Any apps they had belong to the admins now.",
            user.name
        ),
    })
}

/// What deleting a removed user's data took away.
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedData {
    /// Their own folder, `users/<id>/`. False when they had none (a user
    /// added since the server started shares the data folder's).
    pub folder: bool,
    /// Their saved secrets (`u:<id>:…`): email and calendar passwords, their
    /// own MCP servers' tokens.
    pub secrets: usize,
}

/// Delete user `id`'s own folder in `data` (when `own_folder`: the server
/// gives users folders of their own) and their saved secrets. Their
/// workspace folder (`--workspaces`/<name>) stays: it may hold work shared
/// with their login. Blocking.
pub fn delete_data(data: &Path, id: &str, own_folder: bool) -> Result<DeletedData, String> {
    let dir = haruspex_core::user_files::user_dir(data, id)?;
    let folder = own_folder && dir.exists();
    if folder {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
    }
    let secrets = haruspex_services::secrets::delete_prefixed(&format!("u:{id}:"))?;
    log::info!(
        "[users] deleted user {id}'s data: {}, {secrets} saved secret(s)",
        if folder { "their folder" } else { "no folder" }
    );
    Ok(DeletedData { folder, secrets })
}

/// `haruspex-server delete-user-data ID`: what removing user `id` left.
/// Refused for someone who is still a user. The secret store must have been
/// pointed at `data` (`secrets::init`).
pub fn delete_left(data: &Path, id: &str) -> Result<String, String> {
    let (_held, db) = open(data)?;
    if Users::new(db).get(id).is_some() {
        return Err(format!(
            "{id} is still a user: remove them in Settings → Users, with Delete their data."
        ));
    }
    let d = delete_data(data, id, true)?;
    Ok(format!(
        "Deleted {} and {} saved secret(s).",
        if d.folder {
            format!("users/{id}/")
        } else {
            "no folder".into()
        },
        d.secrets
    ))
}

/// The folders in `users/` no current user owns: what removals left.
fn left_behind(data: &Path, users: &[haruspex_services::db::User]) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(haruspex_core::user_files::users_dir(data)) else {
        return Vec::new();
    };
    let mut left: Vec<(String, u64)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| haruspex_core::user_files::user_dir(data, id).is_ok())
        .filter(|id| !users.iter().any(|u| &u.id == id))
        .map(|id| {
            let size = dir_size(&haruspex_core::user_files::users_dir(data).join(&id));
            (id, size)
        })
        .collect();
    left.sort();
    left
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| match e.file_type() {
                    Ok(t) if t.is_dir() => dir_size(&e.path()),
                    Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
                    _ => 0,
                })
                .sum()
        })
        .unwrap_or(0)
}

/// One line a user, then the folders removed users left.
pub fn list(data: &Path) -> Result<String, String> {
    let (_held, db) = open(data)?;
    let users = Users::new(db).list()?;
    let mut out = if users.is_empty() {
        "No users: paired devices and trusted computers get in.".to_string()
    } else {
        lines(&users)
    };
    for (id, size) in left_behind(data, &users) {
        out.push_str(&format!(
            "\nLeft by a removed user: users/{id}/ ({:.1} MB); delete-user-data {id} deletes it",
            size as f64 / 1e6
        ));
    }
    Ok(out)
}

fn lines(users: &[haruspex_services::db::User]) -> String {
    users
        .iter()
        .map(|u| {
            let shell = match u.shell {
                haruspex_services::db::ShellAccess::Off => "",
                haruspex_services::db::ShellAccess::Sandboxed => ", sandboxed shell",
                haruspex_services::db::ShellAccess::HostAccount => ", own shell",
            };
            let deploy = if u.may_deploy && !u.admin {
                ", may deploy"
            } else {
                ""
            };
            let admin = if u.admin { " (admin)" } else { "" };
            format!("{}{admin}{shell}{deploy}", u.name)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_services::owner::clients::Scope;

    fn password_file(dir: &Path, text: &str) -> std::path::PathBuf {
        let p = dir.join("pw");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn the_first_user_is_an_admin_and_takes_the_devices() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        {
            let db = InstanceDb::open(&data.join(DATABASE)).unwrap();
            let clients = Clients::load_from_db(db).unwrap();
            clients.create("Old phone", &Scope::ALL, None).unwrap();
        }
        let pw = password_file(data, "long enough\n");
        let said = add(data, "ann", false, Some(&pw)).unwrap();
        assert!(said.contains("an admin"), "{said}");
        assert!(said.contains("1 paired devices"), "{said}");
        let said = add(data, "bob", false, Some(&pw)).unwrap();
        assert_eq!(said, "Added bob.");
        assert!(add(data, "BOB", false, Some(&pw)).is_err());

        let db = InstanceDb::open(&data.join(DATABASE)).unwrap();
        let ann = Users::new(db.clone()).by_name("ann").unwrap();
        let devices = Clients::load_from_db(db).unwrap().list();
        assert_eq!(devices[0].user_id.as_deref(), Some(ann.id.as_str()));
        assert_eq!(list(data).unwrap(), "ann (admin)\nbob");
    }

    #[test]
    fn a_reset_takes_the_new_password_and_a_short_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        add(data, "ann", true, Some(&password_file(data, "long enough"))).unwrap();
        assert!(reset_password(data, "ann", Some(&password_file(data, "short"))).is_err());
        reset_password(data, "Ann", Some(&password_file(data, "another one"))).unwrap();
        assert!(reset_password(data, "nobody", Some(&password_file(data, "whatever1"))).is_err());
        let db = InstanceDb::open(&data.join(DATABASE)).unwrap();
        let users = Users::new(db);
        assert!(users.sign_in("ann", "another one").is_some());
        assert!(users.sign_in("ann", "long enough").is_none());
    }

    #[test]
    fn a_user_is_let_deploy_and_stopped_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let pw = password_file(data, "long enough");
        add(data, "ann", true, Some(&pw)).unwrap();
        add(data, "bob", false, Some(&pw)).unwrap();
        assert!(set_deploy(data, "ann", false)
            .unwrap_err()
            .contains("admin"));
        assert!(set_deploy(data, "nobody", true).is_err());
        set_deploy(data, "Bob", true).unwrap();
        assert_eq!(list(data).unwrap(), "ann (admin)\nbob, may deploy");
        assert!(set_deploy(data, "bob", false).unwrap().contains("admins"));
        assert_eq!(list(data).unwrap(), "ann (admin)\nbob");
    }

    #[test]
    fn a_running_server_holds_them_off() {
        let dir = tempfile::tempdir().unwrap();
        let _server = lock(dir.path()).unwrap();
        assert!(list(dir.path()).unwrap_err().contains("Stop it first"));
    }

    /// Deleting what a removal left takes the folder, and is refused for
    /// someone who is still a user; `users` lists what is left.
    #[test]
    fn a_removed_users_folder_is_listed_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        add(
            data,
            "ann",
            true,
            Some(&password_file(data, "ann-pass-123")),
        )
        .unwrap();
        let ann = {
            let (_held, db) = open(data).unwrap();
            Users::new(db).by_name("ann").unwrap().id
        };
        let gone = "0f4e2c8a-1b3d-4e5f-8a9b-0c1d2e3f4a5b";
        let left = haruspex_core::user_files::user_dir(data, gone).unwrap();
        std::fs::create_dir_all(left.join("images")).unwrap();
        std::fs::write(left.join("images/a.png"), [0u8; 2000]).unwrap();
        std::fs::create_dir_all(haruspex_core::user_files::user_dir(data, &ann).unwrap()).unwrap();

        let listed = list(data).unwrap();
        assert!(
            listed.contains(&format!("users/{gone}/ (0.0 MB)")),
            "{listed}"
        );
        assert!(!listed.contains(&ann), "Ann's own folder isn't left over");

        assert!(delete_left(data, &ann)
            .unwrap_err()
            .contains("still a user"));
        assert!(delete_left(data, "../etc").is_err());
        assert!(delete_left(data, gone)
            .unwrap()
            .starts_with(&format!("Deleted users/{gone}/")));
        assert!(!left.exists());
        assert!(!list(data).unwrap().contains("Left by"));
        assert_eq!(
            delete_data(data, gone, true).unwrap(),
            DeletedData {
                folder: false,
                secrets: 0
            }
        );
    }
}
