//! The command line, and the owner API's settings it starts from.

use std::path::PathBuf;

use haruspex_core::settings::{get_section_value, SettingsSection};
use haruspex_services::db::Database;
use haruspex_services::owner::api::{OwnerApiConfig, DEFAULT_PORT};
use haruspex_services::owner::trust::OwnerAccess;
use serde_json::{json, Value};

use crate::host::Folders;

pub const USAGE: &str = "\
usage: haruspex-server [options]

  --data-dir DIR    where the database, models and caches live
                    (default: $HARUSPEX_DATA_DIR, else ~/.local/share/haruspex-server)
  --resources DIR   the bundled sidecars and their libraries
                    (default: the folder this program is in)
  --web DIR         the built web client (default: RESOURCES/build)
  --port N          the HTTPS port (default: Settings → Remote control's, else 8788)
  --bind-all        listen on every network, not just this computer
  --pair NAME       add a device and print a link that pairs a browser with it
  --admin           with --pair: the device administers the server (every
                    setting, the devices and Remote control)
  -h, --help        show this";

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub data_dir: Option<PathBuf>,
    pub resources: Option<PathBuf>,
    pub web: Option<PathBuf>,
    pub port: Option<u16>,
    pub bind_all: bool,
    pub pair: Option<String>,
    /// `--pair`'s device gets Settings, which on a server administers it.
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
                "--pair" => o.pair = Some(value("--pair")?),
                "--admin" => o.admin = true,
                "-h" | "--help" => o.help = true,
                other => return Err(format!("unknown option {other}")),
            }
        }
        if o.admin && o.pair.is_none() {
            return Err("--admin goes with --pair NAME".to_string());
        }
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
            cache: data.join("cache"),
            data,
            resources,
            web,
        })
    }
}

/// Remote control as Settings saved it, always on, with the command line's
/// port and `--bind-all` over Settings' own.
pub fn owner_config(db: &Database, options: &Options) -> OwnerApiConfig {
    owner_config_with(db, options.cli_owner())
}

/// [`owner_config`] from the command line's part alone.
pub fn owner_config_with(db: &Database, cli: CliOwner) -> OwnerApiConfig {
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
