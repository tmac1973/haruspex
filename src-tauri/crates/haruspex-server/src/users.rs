//! `haruspex-server add-user`, `reset-password` and `users`: the people who
//! sign in to this server (`haruspex-services`' `owner::users`). Each takes
//! the server's lock, so the server is stopped: its device list lives in
//! memory while it runs, and the first user takes the devices over.

use std::path::Path;

use haruspex_services::db::InstanceDb;
use haruspex_services::owner::clients::Clients;
use haruspex_services::owner::users::Users;

use crate::backup::{lock, prompt_hidden, DATABASE};

fn open(data: &Path) -> Result<(std::fs::File, InstanceDb), String> {
    let held = lock(data)?;
    let db = InstanceDb::open(&data.join(DATABASE))
        .map_err(|e| format!("Can't open the database in {}: {e}", data.display()))?;
    Ok((held, db))
}

/// The password from `file`, `$HARUSPEX_PASSWORD`, or asked for twice.
fn password(file: Option<&Path>, who: &str) -> Result<String, String> {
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

/// One line a user.
pub fn list(data: &Path) -> Result<String, String> {
    let (_held, db) = open(data)?;
    let users = Users::new(db).list()?;
    if users.is_empty() {
        return Ok("No users: paired devices and trusted computers get in.".into());
    }
    Ok(users
        .iter()
        .map(|u| {
            let shell = match u.shell {
                haruspex_services::db::ShellAccess::Off => "",
                haruspex_services::db::ShellAccess::Sandboxed => ", sandboxed shell",
                haruspex_services::db::ShellAccess::HostAccount => ", own shell",
            };
            format!("{}{}{shell}", u.name, if u.admin { " (admin)" } else { "" })
        })
        .collect::<Vec<_>>()
        .join("\n"))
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
    fn a_running_server_holds_them_off() {
        let dir = tempfile::tempdir().unwrap();
        let _server = lock(dir.path()).unwrap();
        assert!(list(dir.path()).unwrap_err().contains("Stop it first"));
    }
}
