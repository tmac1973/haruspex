//! The command line, and the owner API's settings it starts from.

use std::path::{Path, PathBuf};

use haruspex_core::settings::{get_section_value, SettingsSection};
use haruspex_services::db::InstanceDb;
use haruspex_services::owner::api::{OwnerApiConfig, DEFAULT_PORT};
use haruspex_services::owner::forwarded::TrustedProxies;
use haruspex_services::owner::trust::OwnerAccess;
use serde_json::{json, Value};

use crate::host::Folders;

pub const USAGE: &str = "\
usage: haruspex-server [options]
       haruspex-server backup FILE [--with-models] [--encrypt] [--passphrase-file F]
                       [--data-dir DIR]
       haruspex-server restore FILE [--passphrase-file F] [--data-dir DIR]
       haruspex-server add-user NAME [--admin] [--password-file F] [--data-dir DIR]
       haruspex-server reset-password NAME [--password-file F] [--data-dir DIR]
       haruspex-server users [--data-dir DIR]
       haruspex-server allow-deploy NAME [--data-dir DIR]
       haruspex-server deny-deploy NAME [--data-dir DIR]
       haruspex-server delete-user-data ID [--data-dir DIR]
       haruspex-server export-user NAME FILE [--passphrase-file F] [--data-dir DIR]
       haruspex-server import-user FILE [--name NAME] [--admin] [--password-file F]
                       [--passphrase-file F] [--data-dir DIR]
       haruspex-server audit [--since TIME] [--user NAME] [--limit N] [--json]
                       [--data-dir DIR]

  --config FILE     a TOML file that sets any of the options below by name
                    (data-dir = \"/srv/h\", bind-all = true, trusted-proxy =
                    [\"10.0.0.1\"]); the command line wins over it
                    (default: $HARUSPEX_CONFIG, else
                    /etc/haruspex-server/config.toml if it is there)
  --data-dir DIR    where the database, models and caches live
                    (default: the config file's, else $HARUSPEX_DATA_DIR,
                    else ~/.local/share/haruspex-server)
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
  --metrics-token-file FILE
                    serve Prometheus metrics at /api/v1/metrics to a scraper
                    that sends the token in FILE (its first line, 16
                    characters or more) as Authorization: Bearer
  --notify-email-to ADDR
                    email job notices to ADDR as well as logging them:
                    gathered for a minute into one email, at most 6 an hour
  --notify-email-account ACCOUNT
                    send them from this admin email account (its address,
                    label or id; it needs Allow sending in Settings →
                    Integrations → Email); default: the first that has it
  --google-client FILE
                    retired with Sign in with Google: accepted, and ignored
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
--encrypt encrypts the whole archive with it too (name FILE .tar.gz.enc).
restore puts FILE back, asking for the passphrase when FILE is encrypted. Stop the server first. What it replaces is moved
to restore-previous-<time>/ in the data folder.

add-user gives the server a user, who signs in with a name and password.
The first user is always an admin, and gets the devices paired before it;
from then on nobody gets in without signing in as someone. reset-password
gives a user a new password and signs out their browsers. The password
comes from --password-file, $HARUSPEX_PASSWORD or a prompt. users lists
them, and the folders removed users left. delete-user-data deletes one of
those, with the removed user's saved secrets. allow-deploy lets a user make
and publish apps on the connected App Toolchest; deny-deploy ends that, and
their apps stay online and belong to the admins. Stop the server first.

export-user writes one user's chats, sessions, notebooks, jobs, memories,
settings, pictures and sounds to FILE while the server runs; their saved
secrets go in encrypted, as in a backup. import-user adds that person to
this server (stopped, with users already) under a new id, as NAME if given,
with a new password, and with no shell or extra folders.

audit lists who did what, oldest first, while the server runs: sign-ins and
their failures, pairings, throttled addresses, devices, users, settings,
secrets, terminals, jobs and MCP servers, and these commands. Each line has
the time, the user and device, their address, the command and what it acted
on, and whether it went through. --since takes an age (30m, 24h, 7d) or a
time (2026-12-01, 2026-12-01 14:00); --user a user's or device's name or id;
--limit the newest N (default 200); --json every field. Rows go after 90
days, and past 50,000.";

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
pub enum Command {
    #[default]
    Serve,
    Backup(PathBuf),
    Restore(PathBuf),
    AddUser(String),
    ResetPassword(String),
    /// Whether a user may deploy to App Toolchest.
    SetDeploy {
        name: String,
        may_deploy: bool,
    },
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
    /// The audit log.
    Audit,
}

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub command: Command,
    /// `backup`: the models folder too.
    pub with_models: bool,
    /// `backup`: encrypt the whole archive with the passphrase.
    pub encrypt: bool,
    /// `backup` and `restore`: where the passphrase for saved secrets is.
    pub passphrase_file: Option<PathBuf>,
    /// `add-user`, `reset-password` and `import-user`: where the password is.
    pub password_file: Option<PathBuf>,
    /// `import-user`: the name they get here, in place of the export's.
    pub name: Option<String>,
    pub data_dir: Option<PathBuf>,
    /// `--config`: the file the rest comes from when the command line
    /// doesn't say.
    pub config: Option<PathBuf>,
    /// `--metrics-token-file`: where `/api/v1/metrics`' token is.
    pub metrics_token_file: Option<PathBuf>,
    /// `--notify-email-to`: where job notices are emailed.
    pub notify_email_to: Option<String>,
    /// `--notify-email-account`: the admin account they're sent from.
    pub notify_email_account: Option<String>,
    /// `--google-client`: once an OAuth client of the server's own for Google.
    /// Retired with Sign in with Google; still read so an old config starts.
    pub google_client: Option<PathBuf>,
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
    /// `audit`: `--since`, `--user`, `--limit` and `--json`.
    pub since: Option<String>,
    pub user: Option<String>,
    pub limit: Option<u32>,
    pub json: bool,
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
                "--config" => o.config = Some(value("--config")?.into()),
                "--metrics-token-file" => {
                    o.metrics_token_file = Some(value("--metrics-token-file")?.into())
                }
                "--notify-email-to" => o.notify_email_to = Some(value("--notify-email-to")?),
                "--notify-email-account" => {
                    o.notify_email_account = Some(value("--notify-email-account")?)
                }
                "--google-client" => o.google_client = Some(value("--google-client")?.into()),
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
                "--encrypt" => o.encrypt = true,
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
                "allow-deploy" | "deny-deploy" if o.command == Command::Serve => {
                    o.command = Command::SetDeploy {
                        name: value(&arg)?,
                        may_deploy: arg == "allow-deploy",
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
                "audit" if o.command == Command::Serve => o.command = Command::Audit,
                "--since" => o.since = Some(value("--since")?),
                "--user" => o.user = Some(value("--user")?),
                "--limit" => {
                    let v = value("--limit")?;
                    o.limit = Some(
                        v.parse()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or_else(|| format!("--limit {v} is not a count"))?,
                    );
                }
                "--json" => o.json = true,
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
                | Command::SetDeploy { .. }
                | Command::Users
                | Command::DeleteUserData(_)
                | Command::Audit
        );
        if o.command != Command::Audit
            && (o.since.is_some() || o.user.is_some() || o.limit.is_some() || o.json)
        {
            return Err("--since, --user, --limit and --json go with audit".into());
        }
        if !serving
            && (o.pair.is_some()
                || o.port.is_some()
                || o.bind_all
                || o.web.is_some()
                || o.workspaces.is_some()
                || o.cert.is_some()
                || o.key.is_some()
                || o.metrics_token_file.is_some()
                || o.notify_email_to.is_some()
                || o.notify_email_account.is_some()
                || o.google_client.is_some()
                || !o.trusted_proxies.is_empty())
        {
            return Err(
                "backup, restore and the user commands take only --data-dir, --config and their \
                 own options"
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
        if o.encrypt && !matches!(o.command, Command::Backup(_)) {
            return Err("--encrypt goes with backup".into());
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

    /// The command line, with the config file under it: [`Self::parse`],
    /// then whatever the file sets that the command line didn't.
    pub fn load(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut o = Self::parse(args)?;
        if o.help {
            return Ok(o);
        }
        let env = env_path("HARUSPEX_CONFIG", std::env::var_os("HARUSPEX_CONFIG"))?;
        let (path, named) = config_path(o.config.clone(), env);
        match std::fs::read_to_string(&path) {
            Ok(text) => o.merge_file(&path, &text)?,
            Err(e) if named || e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "Can't read the config file {}: {e}",
                    path.display()
                ))
            }
            Err(_) => {}
        }
        if o.notify_email_account.is_some() && o.notify_email_to.is_none() {
            return Err("notify-email-account needs notify-email-to".into());
        }
        Ok(o)
    }

    /// Fill in from a config file at `path` what the command line left
    /// out. One-off commands take only its `data-dir`.
    fn merge_file(&mut self, path: &Path, text: &str) -> Result<(), String> {
        let at = |e: String| format!("{}: {e}", path.display());
        let file: FileConfig = toml::from_str(text).map_err(|e| at(e.to_string()))?;
        // A relative path in the file is from the file's folder.
        let dir = path.parent().unwrap_or(Path::new(""));
        let rel = |p: Option<PathBuf>| p.map(|p| dir.join(p));
        self.data_dir = self.data_dir.take().or(rel(file.data_dir));
        if self.command != Command::Serve {
            return Ok(());
        }
        self.resources = self.resources.take().or(rel(file.resources));
        self.web = self.web.take().or(rel(file.web));
        self.workspaces = self.workspaces.take().or(rel(file.workspaces));
        self.metrics_token_file = self
            .metrics_token_file
            .take()
            .or(rel(file.metrics_token_file));
        self.notify_email_to = self.notify_email_to.take().or(file.notify_email_to);
        self.notify_email_account = self
            .notify_email_account
            .take()
            .or(file.notify_email_account);
        self.google_client = self.google_client.take().or(rel(file.google_client));
        if self.port.is_none() {
            self.port = match file.port {
                Some(0) => return Err(at("port 0 is not a port".into())),
                p => p,
            };
        }
        self.bind_all |= file.bind_all.unwrap_or(false);
        // The command line's certificate comes as a pair, and stays one.
        if self.cert.is_none() && self.key.is_none() {
            self.cert = rel(file.cert);
            self.key = rel(file.key);
            if self.cert.is_some() != self.key.is_some() {
                return Err(at("cert and key go together".into()));
            }
        }
        if self.trusted_proxies.is_empty() {
            for p in file.trusted_proxy.unwrap_or_default() {
                self.trusted_proxies
                    .add(&p)
                    .map_err(|e| at(format!("trusted-proxy: {e}")))?;
            }
        }
        Ok(())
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
            None => match env_path("HARUSPEX_DATA_DIR", std::env::var_os("HARUSPEX_DATA_DIR"))? {
                Some(d) => d,
                None => haruspex_services::env_util::home_dir_string()
                    .map(|h| PathBuf::from(h).join(".local/share/haruspex-server"))
                    .ok_or("No home folder: name one with --data-dir.")?,
            },
        };
        check_data_dir(&data)?;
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

/// A path from the environment variable `name`, when it is set and not
/// empty. It must be absolute: a service's working folder is rarely the one
/// its unit file was written for.
fn env_path(name: &str, value: Option<std::ffi::OsString>) -> Result<Option<PathBuf>, String> {
    let Some(path) = value.filter(|v| !v.is_empty()).map(PathBuf::from) else {
        return Ok(None);
    };
    if !path.is_absolute() {
        return Err(format!(
            "${name} must be an absolute path, not {}",
            path.display()
        ));
    }
    Ok(Some(path))
}

/// The data folder may not be there yet, but must not be something else.
fn check_data_dir(data: &Path) -> Result<(), String> {
    match std::fs::metadata(data) {
        Ok(m) if !m.is_dir() => Err(format!(
            "The data folder {} is not a folder",
            data.display()
        )),
        _ => Ok(()),
    }
}

/// Where the config file is read from when nothing names one.
pub const DEFAULT_CONFIG: &str = "/etc/haruspex-server/config.toml";

/// The config file to read, and whether something named it (then it must be
/// there): `--config`, else `$HARUSPEX_CONFIG`, else [`DEFAULT_CONFIG`].
fn config_path(flag: Option<PathBuf>, env: Option<PathBuf>) -> (PathBuf, bool) {
    match flag.or(env) {
        Some(p) => (p, true),
        None => (PathBuf::from(DEFAULT_CONFIG), false),
    }
}

/// A config file: the serve options by their command-line names, less the
/// dashes. A key it doesn't know is refused, so a typo isn't ignored.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct FileConfig {
    data_dir: Option<PathBuf>,
    resources: Option<PathBuf>,
    web: Option<PathBuf>,
    port: Option<u16>,
    bind_all: Option<bool>,
    workspaces: Option<PathBuf>,
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
    trusted_proxy: Option<Vec<String>>,
    metrics_token_file: Option<PathBuf>,
    notify_email_to: Option<String>,
    notify_email_account: Option<String>,
    google_client: Option<PathBuf>,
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
            .and_then(haruspex_services::owner::trust::link_host),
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
        assert!(
            Options::parse(args(&["backup", "b", "--encrypt"]))
                .unwrap()
                .encrypt
        );
        assert!(Options::parse(args(&["restore", "b", "--encrypt"])).is_err());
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
        for (word, may_deploy) in [("allow-deploy", true), ("deny-deploy", false)] {
            let name = "bob".to_string();
            assert_eq!(
                Options::parse(args(&[word, "bob"])).unwrap().command,
                Command::SetDeploy { name, may_deploy }
            );
            assert!(Options::parse(args(&[word])).is_err());
        }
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
    fn audit_takes_its_filters() {
        let o = Options::parse(args(&[
            "audit", "--since", "7d", "--user", "ann", "--limit", "50", "--json",
        ]))
        .unwrap();
        assert_eq!(o.command, Command::Audit);
        assert_eq!(o.since.as_deref(), Some("7d"));
        assert_eq!(o.user.as_deref(), Some("ann"));
        assert_eq!(o.limit, Some(50));
        assert!(o.json);
        assert!(Options::parse(args(&["audit", "--limit", "0"]))
            .unwrap_err()
            .contains("not a count"));
        assert!(Options::parse(args(&["--since", "1d"]))
            .unwrap_err()
            .contains("go with audit"));
        assert!(Options::parse(args(&["users", "--json"])).is_err());
        assert!(Options::parse(args(&["audit", "--pair", "x"])).is_err());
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

    fn from_file(cmd: &[&str], text: &str) -> Result<Options, String> {
        let mut o = Options::parse(args(cmd))?;
        o.merge_file(Path::new("/etc/haruspex-server/config.toml"), text)?;
        Ok(o)
    }

    #[test]
    fn a_config_file_sets_every_serve_option() {
        let o = from_file(
            &[],
            r#"
            data-dir = "/var/lib/h"
            resources = "/opt/h"
            web = "/opt/h/build"
            port = 9443
            bind-all = true
            workspaces = "/srv/work"
            cert = "/etc/h/fullchain.pem"
            key = "/etc/h/privkey.pem"
            trusted-proxy = ["127.0.0.1", "10.0.0.0/24"]
            metrics-token-file = "metrics-token"
            notify-email-to = "admin@example.com"
            notify-email-account = "Server mail"
            google-client = "google-web-client.json"
            "#,
        )
        .unwrap();
        assert_eq!(o.data_dir, Some("/var/lib/h".into()));
        assert_eq!(o.resources, Some("/opt/h".into()));
        assert_eq!(o.web, Some("/opt/h/build".into()));
        assert_eq!(o.port, Some(9443));
        assert!(o.bind_all);
        assert_eq!(o.workspaces, Some("/srv/work".into()));
        assert_eq!(o.cert, Some("/etc/h/fullchain.pem".into()));
        assert_eq!(o.key, Some("/etc/h/privkey.pem".into()));
        let mut want = TrustedProxies::default();
        want.add("127.0.0.1").unwrap();
        want.add("10.0.0.0/24").unwrap();
        assert_eq!(o.trusted_proxies, want);
        // Relative to the file's folder.
        assert_eq!(
            o.metrics_token_file,
            Some("/etc/haruspex-server/metrics-token".into())
        );
        assert_eq!(o.notify_email_to.as_deref(), Some("admin@example.com"));
        assert_eq!(o.notify_email_account.as_deref(), Some("Server mail"));
        assert_eq!(
            o.google_client,
            Some("/etc/haruspex-server/google-web-client.json".into())
        );
    }

    #[test]
    fn notices_are_emailed_only_when_an_address_is_given() {
        let o = Options::parse(args(&[])).unwrap();
        assert_eq!(o.notify_email_to, None);
        let o = Options::parse(args(&[
            "--notify-email-to",
            "admin@example.com",
            "--notify-email-account",
            "ops@example.com",
        ]))
        .unwrap();
        assert_eq!(o.notify_email_to.as_deref(), Some("admin@example.com"));
        assert_eq!(o.notify_email_account.as_deref(), Some("ops@example.com"));
        assert!(Options::parse(args(&["users", "--notify-email-to", "a@b.c"])).is_err());
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("config.toml");
        std::fs::write(&empty, "").unwrap();
        let config = empty.to_string_lossy().to_string();
        let err =
            Options::load(args(&["--config", &config, "--notify-email-account", "x"])).unwrap_err();
        assert!(err.contains("needs notify-email-to"), "{err}");
    }

    #[test]
    fn the_command_line_wins_over_the_config_file() {
        let file = r#"
            data-dir = "/var/lib/h"
            port = 9443
            cert = "/etc/h/a.pem"
            key = "/etc/h/a.key"
            trusted-proxy = ["127.0.0.1"]
        "#;
        let o = from_file(
            &[
                "--data-dir",
                "/d",
                "--port",
                "9000",
                "--cert",
                "b.pem",
                "--key",
                "b.key",
                "--trusted-proxy",
                "::1",
            ],
            file,
        )
        .unwrap();
        assert_eq!(o.data_dir, Some("/d".into()));
        assert_eq!(o.port, Some(9000));
        assert_eq!(
            (o.cert, o.key),
            (Some("b.pem".into()), Some("b.key".into()))
        );
        let mut want = TrustedProxies::default();
        want.add("::1").unwrap();
        assert_eq!(o.trusted_proxies, want);
        // Nothing in either: the defaults.
        let o = from_file(&[], "").unwrap();
        assert_eq!(o, Options::default());
        // `bind-all = false` doesn't take back the flag.
        assert!(
            from_file(&["--bind-all"], "bind-all = false")
                .unwrap()
                .bind_all
        );
    }

    #[test]
    fn a_one_off_command_takes_only_the_files_data_dir() {
        let o = from_file(
            &["users"],
            "data-dir = \"/var/lib/h\"\nport = 9443\nbind-all = true",
        )
        .unwrap();
        assert_eq!(o.data_dir, Some("/var/lib/h".into()));
        assert_eq!((o.port, o.bind_all), (None, false));
        assert!(Options::parse(args(&["users", "--config", "c.toml"])).is_ok());
        assert!(Options::parse(args(&["users", "--metrics-token-file", "t"])).is_err());
    }

    #[test]
    fn a_bad_config_file_says_what_is_wrong() {
        let err = from_file(&[], "bind_all = true").unwrap_err();
        assert!(err.contains("unknown field `bind_all`"), "{err}");
        assert!(err.contains("/etc/haruspex-server/config.toml"), "{err}");
        assert!(from_file(&[], "port = 0")
            .unwrap_err()
            .contains("not a port"));
        assert!(from_file(&[], "port = 70000").is_err());
        assert!(from_file(&[], "port = \"8788\"").is_err());
        assert!(from_file(&[], "cert = \"c.pem\"")
            .unwrap_err()
            .contains("go together"));
        assert!(from_file(&[], "trusted-proxy = [\"proxy.lan\"]")
            .unwrap_err()
            .contains("trusted-proxy"));
        assert!(from_file(&[], "port = ").is_err());
    }

    #[test]
    fn the_config_file_is_named_or_the_default() {
        let named = config_path(Some("a.toml".into()), Some("b.toml".into()));
        assert_eq!(named, ("a.toml".into(), true));
        assert_eq!(
            config_path(None, Some("b.toml".into())),
            ("b.toml".into(), true)
        );
        assert_eq!(config_path(None, None), (DEFAULT_CONFIG.into(), false));
    }

    #[test]
    fn a_path_from_the_environment_must_be_absolute() {
        assert_eq!(env_path("HARUSPEX_CONFIG", None), Ok(None));
        assert_eq!(env_path("HARUSPEX_CONFIG", Some("".into())), Ok(None));
        // `/etc/h.toml` has no drive, so Windows doesn't call it absolute.
        let full = std::env::temp_dir().join("h.toml");
        assert_eq!(
            env_path("HARUSPEX_CONFIG", Some(full.clone().into())),
            Ok(Some(full))
        );
        let err = env_path("HARUSPEX_DATA_DIR", Some("data".into())).unwrap_err();
        assert!(
            err.contains("$HARUSPEX_DATA_DIR must be an absolute path"),
            "{err}"
        );
        assert!(env_path("HARUSPEX_CONFIG", Some("./c.toml".into())).is_err());
    }

    #[test]
    fn the_data_folder_must_be_a_folder_when_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_data_dir(dir.path()).is_ok());
        assert!(check_data_dir(&dir.path().join("not-yet")).is_ok());
        let file = dir.path().join("a-file");
        std::fs::write(&file, "").unwrap();
        let err = check_data_dir(&file).unwrap_err();
        assert!(err.contains("is not a folder"), "{err}");
        let o = Options::parse(args(&["--data-dir", file.to_str().unwrap()])).unwrap();
        assert!(o.folders().is_err());
        let o = Options::parse(args(&["--data-dir", dir.path().to_str().unwrap()])).unwrap();
        assert_eq!(o.folders().unwrap().data, dir.path());
    }

    #[test]
    fn a_named_config_file_must_be_there() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope.toml");
        let err = Options::load(args(&["--config", missing.to_str().unwrap()])).unwrap_err();
        assert!(err.contains("Can't read the config file"), "{err}");
        let file = dir.path().join("c.toml");
        std::fs::write(&file, "port = 9100\n").unwrap();
        let o = Options::load(args(&["--config", file.to_str().unwrap()])).unwrap();
        assert_eq!(o.port, Some(9100));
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
}
