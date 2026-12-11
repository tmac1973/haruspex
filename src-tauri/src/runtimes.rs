//! Resolving the bundled Node/npm and uv runtimes.
//!
//! MCP servers are third-party programs published to npm or PyPI. Shipping the
//! runtimes that install and launch them is what lets a non-technical user add
//! an integration without ever opening a terminal — see
//! `plan/archive/integrations-expansion/phase-01-bundled-runtimes.md`. `uv` provisions
//! its own CPython on demand, so Python itself is not bundled.
//!
//! **Why paths rather than `sidecar_process::sidecar_command`.** That builds a
//! piped command for a sidecar we spawn and read ourselves. MCP needs a
//! long-lived child whose stdin/stdout *are* the protocol transport, spawned
//! by rmcp from a `tokio::process::Command`, so this module hands back real
//! filesystem paths instead.
//!
//! **Layouts.** Tauri copies `bundle.externalBin` entries next to the running
//! executable — `target/debug/haruspex-node` under `tauri dev`, the install's
//! bin directory when packaged — so one lookup covers both. The npm tree is a
//! bundle *resource*, and resources are not staged into `target/` during dev,
//! so it follows the source-tree-first pattern `shell::integration_dir` already
//! uses.
//!
//! **Why every bundled binary is `haruspex-` prefixed.** That install bin
//! directory is `/usr/bin` on Linux: the deb and rpm bundlers put the app and
//! all of its sidecars there, under the externalBin stem with the target
//! triple stripped. Shipping a file called `node` or `uv` means claiming a
//! name the distribution has already given to a real package, and rpm refuses
//! the whole transaction rather than let two packages own one path — so the
//! app would not install at all on a machine that has nodejs or uv. The prefix
//! keeps us inside our own namespace. [`node_shim_dir`] covers the one thing
//! it costs.
//!
//! **npm is never a shim.** It is invoked as `node <npm-cli.js>`. The platform
//! `npm` / `npm.cmd` wrappers resolve their own interpreter off `PATH`, and a
//! `PATH` we do not control is exactly how a "works on my machine" bug reaches
//! someone else's install. For the same reason every spawned runtime gets a
//! scrubbed environment rather than inheriting the user's shell.

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub use haruspex_services::runtimes::*;

/// Which bundled runtimes actually resolved.
///
/// The settings UI shows this so a broken install is explained up front, with
/// the acquisition kinds it breaks disabled — rather than letting the failure
/// surface as a spawn error in the middle of a conversation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeAvailability {
    pub node: bool,
    pub npm: bool,
    pub uv: bool,
}

impl RuntimeAvailability {
    /// True when everything needed to install and launch an MCP server is
    /// present. npm without node is useless, so this is not just a count.
    #[cfg(test)]
    pub fn is_complete(&self) -> bool {
        self.node && self.npm && self.uv
    }

    /// The runtimes that are missing, for a message the user can act on. The
    /// frontend composes the message; this is the fact it needs.
    #[cfg(test)]
    pub fn missing(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.node {
            out.push("node");
        }
        if !self.npm {
            out.push("npm");
        }
        if !self.uv {
            out.push("uv");
        }
        out
    }
}

/// Absolute path to npm's CLI entry point, `npm/bin/npm-cli.js`.
pub fn npm_cli_path(app: &AppHandle) -> Result<PathBuf, String> {
    npm_cli_path_in(app.path().resource_dir().ok().as_deref())
}

/// Where this app keeps the bundled npm and node's shim.
pub fn npm_places(app: &AppHandle) -> NpmPlaces {
    NpmPlaces {
        resource_dir: app.path().resource_dir().ok(),
        local_data_dir: app.path().app_local_data_dir().ok(),
    }
}

/// Which runtimes resolved on this install.
#[tauri::command]
pub async fn mcp_runtimes_available(app: AppHandle) -> Result<RuntimeAvailability, String> {
    Ok(runtimes_available(&app))
}

fn runtimes_available(app: &AppHandle) -> RuntimeAvailability {
    RuntimeAvailability {
        node: node_path().is_ok(),
        npm: npm_cli_path(app).is_ok(),
        uv: uv_path().is_ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The regression guard for the packaging bug this prefix exists to fix.
    ///
    /// The deb and rpm bundlers install every `externalBin` into `/usr/bin`
    /// under its stem with the triple stripped, and rpm fails the whole
    /// transaction when two packages claim one path. `node`, `uv`, `ruff`,
    /// `llama-server`, `koko`, `ffmpeg` and `ffprobe` are all names Fedora ships packages for, so
    /// an unprefixed entry here is an app that cannot be installed.
    #[test]
    fn every_bundled_binary_stays_out_of_the_distro_namespace() {
        let conf = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&conf).unwrap()).unwrap();
        let external = parsed["bundle"]["externalBin"].as_array().unwrap();
        assert!(!external.is_empty(), "externalBin should not be empty");
        for wanted in [
            "binaries/haruspex-ffmpeg",
            "binaries/haruspex-ffprobe",
            "binaries/haruspex-melt",
        ] {
            assert!(
                external.iter().any(|e| e.as_str() == Some(wanted)),
                "{wanted} should be bundled"
            );
        }
        for entry in external {
            let path = entry.as_str().unwrap();
            let stem = path.rsplit('/').next().unwrap();
            assert!(
                stem.starts_with("haruspex-"),
                "externalBin {path} installs /usr/bin/{stem}, a name we do not own"
            );
        }
    }

    #[test]
    fn availability_reports_what_is_missing() {
        let all = RuntimeAvailability {
            node: true,
            npm: true,
            uv: true,
        };
        assert!(all.is_complete());
        assert!(all.missing().is_empty());

        let no_npm = RuntimeAvailability {
            node: true,
            npm: false,
            uv: true,
        };
        assert!(!no_npm.is_complete(), "node alone cannot install a server");
        assert_eq!(no_npm.missing(), vec!["npm"]);

        let none = RuntimeAvailability {
            node: false,
            npm: false,
            uv: false,
        };
        assert_eq!(none.missing(), vec!["node", "npm", "uv"]);
    }
}
