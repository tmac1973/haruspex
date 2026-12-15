//! The command line, and the owner API's settings it starts from.

use std::path::PathBuf;

use haruspex_core::settings::{get_section_value, SettingsSection};
use haruspex_services::db::InstanceDb;
use haruspex_services::owner::api::{OwnerApiConfig, DEFAULT_PORT};
use haruspex_services::owner::forwarded::TrustedProxies;
use haruspex_services::owner::trust::OwnerAccess;
use serde_json::{json, Value};

use crate::host::Folders;

pub const USAGE: &str = "\
usage: haruspex-server [options]
       haruspex-server backup FILE [--with-models] [--passphrase-file F] [--data-dir DIR]
       haruspex-server restore FILE [--passphrase-file F] [--data-dir DIR]
       haruspex-server add-user NAME [--admin] [--password-file F] [--data-dir DIR]
       haruspex-server reset-password NAME [--password-file F] [--data-dir DIR]
       haruspex-server users [--data-dir DIR]
       haruspex-server delete-user-data ID [--data-dir DIR]
       haruspex-server export-user NAME FILE [--passphrase-file F] [--data-dir DIR]
       haruspex-server import-user FILE [--name NAME] [--admin] [--password-file F]
                       [--passphrase-file F] [--data-dir DIR]

  --data-dir DIR    where the database, models and caches live
                    (default: $HARUSPEX_DATA_DIR, else ~/.local/share/haruspex-server)
  --resources DIR   the bundled sidecars and their libraries
                    (default: the folder this program is in)
  --web DIR         the built web client (default: RESOURCES/build)
  --port N          the HTTPS port (default: Settings → Remote control's, else 8788)
  --bind-all        listen on every network, not just this computer
  --cert FILE       serve HTTPS with this certificate (PEM, the chain after
                    it) in place of the one the server makes; needs --key
  --key FILE        the private key for --cert (PEM)
  --trusted-proxy ADDR
                    a reverse proxy in front (an address or a range like
                    10.0.0.0/24; give it again for more): its X-Forwarded-For
                    names the client, for the sign-in throttle, the trusted
                    computers and this-computer-only
  --workspaces DIR  where each user's own folder is made, DIR/<name>, the
                    only folders someone who isn't an admin works in
                    (default: /srv/haruspex)
  --pair NAME       add a device and print a link that pairs a browser with it
                    (a server with no users only)
  --admin           with --pair: the device administers the server (every
                    setting, the devices and Remote control); with add-user:
                    the user does
  -h, --help        show this

backup writes the instance (database, notebooks, pictures, sounds, voices,
skills, devices) to FILE, a .tar.gz, while the server runs. Models, MCP
installs and caches are left out; --with-models adds the models. Saved
secrets go in encrypted with a passphrase from --passphrase-file,
$HARUSPEX_BACKUP_PASSPHRASE or a prompt; with none they're left out.
restore puts FILE back. Stop the server first. What it replaces is moved
to restore-previous-<time>/ in the data folder.

add-user gives the server a user, who signs in with a name and password.
The first user is always an admin, and gets the devices paired before it;
from then on nobody gets in without signing in as someone. reset-password
gives a user a new password and signs out their browsers. The password
comes from --password-file, $HARUSPEX_PASSWORD or a prompt. users lists
them, and the folders removed users left. delete-user-data deletes one of
those, with the removed user's saved secrets. Stop the server first.

export-user writes one user's chats, sessions, notebooks, jobs, memories,
settings, pictures and sounds to FILE while the server runs; their saved
secrets go in encrypted, as in a backup. import-user adds that person to
this server (stopped, with users already) under a new id, as NAME if given,
with a new password, and with no shell or extra folders.";

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
pub enum Command {
    #[default]
    Serve,
    Backup(PathBuf),
    Restore(PathBuf),
    AddUser(String),
    ResetPassword(String),
    Users,
    /// What removing a user left: their folder and saved secrets.
    DeleteUserData(String),
    /// One user's data, to FILE.
    ExportUser {
        name: String,
        file: PathBuf,
    },
    /// A user `export-user` wrote, added here.
    ImportUser(PathBuf),
}

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub command: Command,
    /// `backup`: the models folder too.
    pub with_models: bool,
    /// `backup` and `restore`: where the passphrase for saved secrets is.
    pub passphrase_file: Option<PathBuf>,
    /// `add-user`, `reset-password` and `import-user`: where the password is.
    pub password_file: Option<PathBuf>,
    /// `import-user`: the name they get here, in place of the export's.
    pub name: Option<String>,
    pub data_dir: Option<PathBuf>,
    /// Where users' own folders are made (`workspaces`).
    pub workspaces: Option<PathBuf>,
    pub resources: Option<PathBuf>,
    pub web: Option<PathBuf>,
    pub port: Option<u16>,
    pub bind_all: bool,
    /// `--cert` and `--key`: a certificate of the server's own.
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
    /// `--trusted-proxy`, each time it's given.
    pub trusted_proxies: TrustedProxies,
    pub pair: Option<String>,
    /// `--pair`'s device gets Settings, which on a server administers it;
    /// `add-user`'s user is an admin.
    pub admin: bool,
    pub help: bool,
}

/// What the command line says about Remote control, over Settings' own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CliOwner {
    pub port: Option<u16>,
    pub bind_all: bool,
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut o = Options::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |name: &str| {
                args.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match arg.as_str() {
                "--data-dir" => o.data_dir = Some(value("--data-dir")?.into()),
                "--resources" => o.resources = Some(value("--resources")?.into()),
                "--workspaces" => o.workspaces = Some(value("--workspaces")?.into()),
                "--web" => o.web = Some(value("--web")?.into()),
                "--port" => {
                    let v = value("--port")?;
                    o.port = Some(
                        v.parse()
                            .ok()
                            .filter(|p| *p > 0)
                            .ok_or_else(|| format!("--port {v} is not a port"))?,
                    );
                }
                "--bind-all" => o.bind_all = true,
                "--cert" => o.cert = Some(value("--cert")?.into()),
                "--key" => o.key = Some(value("--key")?.into()),
                "--trusted-proxy" => o
                    .trusted_proxies
                    .add(&value("--trusted-proxy")?)
                    .map_err(|e| format!("--trusted-proxy: {e}"))?,
                "--pair" => o.pair = Some(value("--pair")?),
                "--admin" => o.admin = true,
                "--with-models" => o.with_models = true,
                "--passphrase-file" => o.passphrase_file = Some(value("--passphrase-file")?.into()),
                "--password-file" => o.password_file = Some(value("--password-file")?.into()),
                "--name" => o.name = Some(value("--name")?),
                "backup" | "restore" if o.command == Command::Serve => {
                    let file: PathBuf = value(&arg)?.into();
                    o.command = if arg == "backup" {
                        Command::Backup(file)
                    } else {
                        Command::Restore(file)
                    };
                }
                "add-user" | "reset-password" if o.command == Command::Serve => {
                    let name = value(&arg)?;
                    o.command = if arg == "add-user" {
                        Command::AddUser(name)
                    } else {
                        Command::ResetPassword(name)
                    };
                }
                "users" if o.command == Command::Serve => o.command = Command::Users,
                "delete-user-data" if o.command == Command::Serve => {
                    o.command = Command::DeleteUserData(value(&arg)?);
                }
                "export-user" if o.command == Command::Serve => {
                    let name = value(&arg)?;
                    let file = value(&arg)?.into();
                    o.command = Command::ExportUser { name, file };
                }
                "import-user" if o.command == Command::Serve => {
                    o.command = Command::ImportUser(value(&arg)?.into());
                }
                "-h" | "--help" => o.help = true,
                other => return Err(format!("unknown option {other}")),
            }
        }
        let serving = o.command == Command::Serve;
        let backing_up = matches!(
            o.command,
            Command::Backup(_)
                | Command::Restore(_)
                | Command::ExportUser { .. }
                | Command::ImportUser(_)
        );
        let importing = matches!(o.command, Command::ImportUser(_));
        let user_cmd = matches!(
            o.command,
            Command::AddUser(_)
                | Command::ResetPassword(_)
                | Command::Users
                | Command::DeleteUserData(_)
        );
        if !serving
            && (o.pair.is_some()
                || o.port.is_some()
                || o.bind_all
                || o.web.is_some()
                || o.workspaces.is_some()
                || o.cert.is_some()
                || o.key.is_some()
                || !o.trusted_proxies.is_empty())
        {
            return Err(
                "backup, restore and the user commands take only --data-dir and their own options"
                    .into(),
            );
        }
        if o.cert.is_some() != o.key.is_some() {
            return Err("--cert and --key go together".into());
        }
        if !backing_up && o.passphrase_file.is_some() {
            return Err(
                "--passphrase-file goes with backup, restore, export-user or import-user".into(),
            );
        }
        if o.with_models && !matches!(o.command, Command::Backup(_)) {
            return Err("--with-models goes with backup".into());
        }
        if o.password_file.is_some()
            && !importing
            && !matches!(o.command, Command::AddUser(_) | Command::ResetPassword(_))
        {
            return Err("--password-file goes with add-user, reset-password or import-user".into());
        }
        if o.name.is_some() && !importing {
            return Err("--name goes with import-user".into());
        }
        let admin_fits = o.pair.is_some() || importing || matches!(o.command, Command::AddUser(_));
        if o.admin && !admin_fits {
            return Err("--admin goes with --pair NAME, add-user NAME or import-user".to_string());
        }
        debug_assert!(serving || backing_up || user_cmd);
        Ok(o)
    }

    pub fn cli_owner(&self) -> CliOwner {
        CliOwner {
            port: self.port,
            bind_all: self.bind_all,
        }
    }

    pub fn folders(&self) -> Result<Folders, String> {
        let data = match &self.data_dir {
            Some(d) => d.clone(),
            None => match std::env::var_os("HARUSPEX_DATA_DIR").filter(|v| !v.is_empty()) {
                Some(d) => PathBuf::from(d),
                None => haruspex_services::env_util::home_dir_string()
                    .map(|h| PathBuf::from(h).join(".local/share/haruspex-server"))
                    .ok_or("No home folder: name one with --data-dir.")?,
            },
        };
        let resources = self.resources.clone().or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(PathBuf::from))
        });
        let web = self
            .web
            .clone()
            .or_else(|| resources.as_ref().map(|r| r.join("build")))
            .filter(|w| w.join("index.html").is_file());
        Ok(Folders {
            workspaces: self
                .workspaces
                .clone()
                .unwrap_or_else(|| PathBuf::from(haruspex_core::workspaces::DEFAULT_BASE)),
            cache: data.join("cache"),
            data,
            resources,
            web,
        })
    }
}

/// Remote control as Settings saved it, always on, with the command line's
/// port and `--bind-all` over Settings' own.
pub fn owner_config(db: &InstanceDb, options: &Options) -> OwnerApiConfig {
    owner_config_with(db, options.cli_owner())
}

/// [`owner_config`] from the command line's part alone.
pub fn owner_config_with(db: &InstanceDb, cli: CliOwner) -> OwnerApiConfig {
    let saved = get_section_value(db, SettingsSection::Remote)
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    config_from(&saved, cli)
}

fn config_from(saved: &Value, options: CliOwner) -> OwnerApiConfig {
    let port = options.port.unwrap_or_else(|| {
        saved
            .get("ownerApiPort")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
            .unwrap_or(DEFAULT_PORT)
    });
    let bind_all = options.bind_all
        || saved
            .get("ownerApiBindAll")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let access = json!({
        "mode": saved.get("ownerApiAccess").cloned().unwrap_or(json!("tokens")),
        "trustedHosts": saved.get("ownerApiTrustedHosts").cloned().unwrap_or(json!([])),
        "extraHost": saved
            .get("ownerApiLinkBase")
            .and_then(Value::as_str)
            .and_then(link_host),
        "trustedSettings": saved
            .get("ownerApiTrustedSettings")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    });
    OwnerApiConfig {
        enabled: true,
        port,
        bind_all,
        access: serde_json::from_value::<OwnerAccess>(access).unwrap_or_default(),
    }
}

/// The host of Settings' link address (`https://box.lan:8788` → `box.lan`).
fn link_host(base: &str) -> Option<String> {
    let base = base.trim();
    if base.is_empty() {
        return None;
    }
    let with_scheme = if base.contains("://") {
        base.to_string()
    } else {
        format!("https://{base}")
    };
    url::Url::parse(&with_scheme)
        .ok()?
        .host_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_services::owner::trust::AccessMode;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_command_line_is_read() {
        let o = Options::parse(args(&[
            "--data-dir",
            "/srv/h",
            "--port",
            "9000",
            "--bind-all",
            "--pair",
            "laptop",
        ]))
        .unwrap();
        assert_eq!(o.data_dir, Some(PathBuf::from("/srv/h")));
        assert_eq!(o.port, Some(9000));
        assert!(o.bind_all);
        assert_eq!(o.pair.as_deref(), Some("laptop"));
    }

    #[test]
    fn a_certificate_and_proxies_are_read() {
        let o = Options::parse(args(&[
            "--cert",
            "/etc/h/fullchain.pem",
            "--key",
            "/etc/h/privkey.pem",
            "--trusted-proxy",
            "127.0.0.1",
            "--trusted-proxy",
            "10.0.0.0/24",
        ]))
        .unwrap();
        assert_eq!(o.cert, Some(PathBuf::from("/etc/h/fullchain.pem")));
        assert_eq!(o.key, Some(PathBuf::from("/etc/h/privkey.pem")));
        let mut want = TrustedProxies::default();
        want.add("127.0.0.1").unwrap();
        want.add("10.0.0.0/24").unwrap();
        assert_eq!(o.trusted_proxies, want);

        assert!(Options::parse(args(&["--cert", "c.pem"]))
            .unwrap_err()
            .contains("go together"));
        assert!(Options::parse(args(&["--key", "k.pem"]))
            .unwrap_err()
            .contains("go together"));
        assert!(Options::parse(args(&["--trusted-proxy", "proxy.lan"]))
            .unwrap_err()
            .contains("--trusted-proxy"));
        assert!(Options::parse(args(&["users", "--trusted-proxy", "::1"])).is_err());
    }

    #[test]
    fn a_bad_command_line_says_what_is_wrong() {
        assert!(Options::parse(args(&["--port", "0"]))
            .unwrap_err()
            .contains("not a port"));
        assert!(Options::parse(args(&["--port"]))
            .unwrap_err()
            .contains("needs a value"));
        assert!(Options::parse(args(&["--data-dir", "--bind-all"]))
            .unwrap_err()
            .contains("needs a value"));
        assert!(Options::parse(args(&["--window"]))
            .unwrap_err()
            .contains("unknown option"));
    }

    #[test]
    fn backup_and_restore_take_a_file_and_their_own_options() {
        let o = Options::parse(args(&[
            "backup",
            "/srv/b.tar.gz",
            "--with-models",
            "--passphrase-file",
            "/root/p",
        ]))
        .unwrap();
        assert_eq!(o.command, Command::Backup("/srv/b.tar.gz".into()));
        assert!(o.with_models);
        assert_eq!(o.passphrase_file, Some("/root/p".into()));
        let r = Options::parse(args(&["--data-dir", "/d", "restore", "b.tar.gz"])).unwrap();
        assert_eq!(r.command, Command::Restore("b.tar.gz".into()));
        assert!(Options::parse(args(&["backup"])).is_err(), "needs a file");
        assert!(Options::parse(args(&["backup", "b", "--pair", "x"])).is_err());
        assert!(Options::parse(args(&["restore", "b", "--with-models"])).is_err());
        assert!(Options::parse(args(&["--with-models"])).is_err());
    }

    #[test]
    fn the_user_commands_take_a_name_and_their_own_options() {
        let o = Options::parse(args(&[
            "add-user",
            "ann",
            "--admin",
            "--password-file",
            "p",
        ]))
        .unwrap();
        assert_eq!(o.command, Command::AddUser("ann".into()));
        assert!(o.admin);
        assert_eq!(o.password_file.as_deref(), Some(std::path::Path::new("p")));
        let o = Options::parse(args(&["reset-password", "ann"])).unwrap();
        assert_eq!(o.command, Command::ResetPassword("ann".into()));
        assert_eq!(
            Options::parse(args(&["users"])).unwrap().command,
            Command::Users
        );
        assert!(Options::parse(args(&["add-user"])).is_err());
        assert!(Options::parse(args(&["users", "--admin"])).is_err());
        assert_eq!(
            Options::parse(args(&["delete-user-data", "abc"]))
                .unwrap()
                .command,
            Command::DeleteUserData("abc".into())
        );
        assert!(Options::parse(args(&["delete-user-data"])).is_err());
        assert!(Options::parse(args(&["delete-user-data", "abc", "--admin"])).is_err());
        let o = Options::parse(args(&[
            "export-user",
            "bob",
            "/b/bob.tar.gz",
            "--passphrase-file",
            "p",
        ]))
        .unwrap();
        assert_eq!(
            o.command,
            Command::ExportUser {
                name: "bob".into(),
                file: "/b/bob.tar.gz".into()
            }
        );
        assert!(Options::parse(args(&["export-user", "bob"])).is_err());
        assert!(Options::parse(args(&["export-user", "bob", "f", "--admin"])).is_err());
        let o = Options::parse(args(&[
            "import-user",
            "bob.tar.gz",
            "--name",
            "rob",
            "--admin",
            "--password-file",
            "pw",
        ]))
        .unwrap();
        assert_eq!(o.command, Command::ImportUser("bob.tar.gz".into()));
        assert_eq!((o.name.as_deref(), o.admin), (Some("rob"), true));
        assert!(Options::parse(args(&["add-user", "bob", "--name", "rob"])).is_err());
        assert!(Options::parse(args(&["import-user", "f", "--with-models"])).is_err());
        assert!(Options::parse(args(&["reset-password", "ann", "--admin"])).is_err());
        assert!(Options::parse(args(&["add-user", "ann", "--pair", "x"])).is_err());
        assert!(Options::parse(args(&["--password-file", "p"])).is_err());
        assert!(Options::parse(args(&["add-user", "a", "--with-models"])).is_err());
    }

    #[test]
    fn admin_goes_with_a_pairing() {
        let o = Options::parse(args(&["--pair", "laptop", "--admin"])).unwrap();
        assert_eq!(o.pair.as_deref(), Some("laptop"));
        assert!(o.admin);
        assert!(Options::parse(args(&["--admin"]))
            .unwrap_err()
            .contains("--pair"));
    }

    #[test]
    fn nothing_saved_serves_this_computer_on_the_default_port_with_tokens() {
        let c = config_from(&Value::Null, CliOwner::default());
        assert!(c.enabled);
        assert_eq!(c.port, DEFAULT_PORT);
        assert!(!c.bind_all);
        assert_eq!(c.access.mode, AccessMode::Tokens);
    }

    #[test]
    fn settings_are_followed_and_the_command_line_wins() {
        let saved = json!({
            "ownerApiPort": 9100,
            "ownerApiBindAll": false,
            "ownerApiAccess": "trusted",
            "ownerApiTrustedHosts": ["desk.lan"],
            "ownerApiLinkBase": "https://box.lan:9100",
            "ownerApiTrustedSettings": true
        });
        let c = config_from(&saved, CliOwner::default());
        assert_eq!(c.port, 9100);
        assert_eq!(c.access.mode, AccessMode::Trusted);
        assert_eq!(c.access.trusted_hosts, vec!["desk.lan".to_string()]);
        assert_eq!(c.access.extra_host.as_deref(), Some("box.lan"));
        assert!(c.access.trusted_settings);
        let o = Options {
            port: Some(9200),
            bind_all: true,
            ..Options::default()
        };
        let c = config_from(&saved, o.cli_owner());
        assert_eq!(c.port, 9200);
        assert!(c.bind_all);
    }

    #[test]
    fn the_link_host_comes_with_or_without_a_scheme() {
        assert_eq!(link_host("box.lan:8788").as_deref(), Some("box.lan"));
        assert_eq!(link_host("https://box.lan/").as_deref(), Some("box.lan"));
        assert_eq!(link_host("  "), None);
    }
}
