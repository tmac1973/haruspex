//! Installing a catalog server onto the machine.
//!
//! Modelled on `ModelManager` in `models.rs`, which already solves this exact
//! problem for model weights: staged download, checksum verification, progress
//! events the UI can draw a bar from, cancellation, and cleanup of a failed
//! partial. The `DownloadProgress` struct is reused rather than cloned, on a
//! separate event channel.
//!
//! # Installs are explicit and up front
//!
//! Never `npx -y` at launch. That single decision is what makes launches
//! offline-capable, fast and version-pinned, and it is what turns an install
//! failure into a progress bar with an error message instead of opaque npm
//! output in the middle of a conversation. It is also why the catalog pins
//! exact versions rather than ranges.
//!
//! # One directory per server
//!
//! `<app_data>/mcp/servers/<server-id>/` holds everything a server owns: its
//! package tree, its virtualenv, its credentials file. Uninstall is therefore a
//! directory removal plus one settings entry, with nothing left behind in a
//! shared location to rot.
//!
//! Installation happens in `<server-id>.installing` and is renamed into place
//! only on success, so a cancelled or failed install leaves nothing that looks
//! like a working server.

use crate::process_util::exe_name;
use log::info;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
use super::catalog::is_contained_relative;
use super::catalog::is_plain_filename;
use tokio::sync::Mutex;

use super::catalog::{resolve_env, Acquisition, CatalogEntry};
use super::manifest::{self, InstallManifest};
use super::process::SpawnConfig;
use super::server_config::{McpServerConfig, McpServerSource};
use crate::http_util::{stream_to_file, DownloadError};
use crate::models::DownloadProgress;
use crate::proxy::{apply_proxy, proxy_env, ProxyConfig, ProxyUse};
use crate::runtimes;

/// Progress events land here rather than on `download-progress`, so a model
/// download and a server install can be in flight at once without the two
/// progress bars fighting.
pub const INSTALL_PROGRESS_EVENT: &str = "mcp-install-progress";

/// Suffix for the staging directory. Never a valid server id, because ids are
/// UUIDs the frontend makes.
pub const STAGING_SUFFIX: &str = ".installing";

/// Starts the error a blocked version is refused with, so the frontend can tell
/// it from a failure and say why without parsing prose.
pub const BLOCKED_VERSION_PREFIX: &str = "BLOCKED_VERSION:";

/// Placeholder an entry's `env` can use for the server's own directory.
const SERVER_DIR_PLACEHOLDER: &str = "$serverDir";

/// What an install needs from the binary running it: where servers live,
/// where the bundled npm is, and who hears about progress.
#[derive(Clone)]
pub struct InstallEnv {
    /// `<data>/mcp/servers/`.
    pub servers_root: PathBuf,
    pub npm: runtimes::NpmPlaces,
    /// Told each stage and byte count, for a progress bar.
    pub progress: Arc<dyn Fn(DownloadProgress) + Send + Sync>,
}

impl InstallEnv {
    /// An install that reports nowhere, with npm found beside the executable.
    pub fn quiet(servers_root: PathBuf) -> Self {
        Self {
            servers_root,
            npm: runtimes::NpmPlaces::default(),
            progress: Arc::new(|_| {}),
        }
    }

    /// `<servers_root>/<server_id>`.
    pub fn server_dir(&self, server_id: &str) -> PathBuf {
        self.servers_root.join(server_id)
    }
}

/// Tauri-managed install state: just the cancel flag, so an in-flight install
/// can be stopped from the UI.
#[derive(Default)]
pub struct McpInstaller {
    cancel: Mutex<bool>,
}

impl McpInstaller {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn cancel(&self) {
        *self.cancel.lock().await = true;
    }

    async fn reset_cancel(&self) {
        *self.cancel.lock().await = false;
    }

    async fn cancelled(&self) -> bool {
        *self.cancel.lock().await
    }

    /// Install a catalog entry into this server's own directory.
    ///
    /// Any failure — including cancellation — removes the staging directory, so
    /// a retry starts clean and a half-installed server never becomes
    /// startable.
    pub async fn install(
        &self,
        env: &InstallEnv,
        entry: &CatalogEntry,
        server_id: &str,
        proxy: Option<&ProxyConfig>,
    ) -> Result<PathBuf, String> {
        not_hosted(entry)?;
        self.reset_cancel().await;
        let final_dir = env.server_dir(server_id);
        let staging = staging_dir(&final_dir);

        let _ = tokio::fs::remove_dir_all(&staging).await;
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| format!("could not create {}: {e}", staging.display()))?;

        let result = match self.install_into(env, entry, &staging, proxy).await {
            // Written before the rename, so a directory that exists under the
            // server's id always says what is in it.
            Ok(()) => InstallManifest::for_install(&staging, entry)
                .and_then(|manifest| manifest.write(&staging)),
            Err(e) => Err(e),
        };

        match result {
            Ok(()) => {
                let _ = tokio::fs::remove_dir_all(&final_dir).await;
                tokio::fs::rename(&staging, &final_dir)
                    .await
                    .map_err(|e| format!("could not finalize install: {e}"))?;
                info!("mcp: installed {} for server {server_id}", entry.id);
                emit(env, "Installed", 1, 1);
                Ok(final_dir)
            }
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                Err(e)
            }
        }
    }

    /// Install the current pin beside an installed server, for
    /// [`super::update::swap`] to put in place. The installed server is not
    /// touched, so it keeps running while this downloads.
    pub async fn stage_update(
        &self,
        env: &InstallEnv,
        entry: &CatalogEntry,
        server_id: &str,
        proxy: Option<&ProxyConfig>,
    ) -> Result<(), String> {
        self.reset_cancel().await;
        let final_dir = env.server_dir(server_id);
        if !final_dir.is_dir() {
            return Err(format!("{} is not installed", entry.name));
        }
        let staging = staging_dir(&final_dir);
        let _ = tokio::fs::remove_dir_all(&staging).await;
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| format!("could not create {}: {e}", staging.display()))?;
        let result = match self.install_into(env, entry, &staging, proxy).await {
            Ok(()) => InstallManifest::for_install(&staging, entry)
                .and_then(|manifest| manifest.write(&staging)),
            Err(e) => Err(e),
        };
        match result {
            Ok(()) => {
                info!("mcp: staged {} for server {server_id}", entry.id);
                emit(env, "Installed", 1, 1);
                Ok(())
            }
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                Err(e)
            }
        }
    }

    async fn install_into(
        &self,
        env: &InstallEnv,
        entry: &CatalogEntry,
        dir: &Path,
        proxy: Option<&ProxyConfig>,
    ) -> Result<(), String> {
        match &entry.acquisition {
            Acquisition::Npm {
                package, version, ..
            } => {
                emit(env, &format!("Installing {package}"), 0, 0);
                let mut cmd = runtimes::npm_command_in(&env.npm)?;
                // npm reaches the registry itself, so it needs telling where
                // the proxy is; runtimes::npm_command scrubbed the ambient
                // environment, so this is set rather than inherited.
                for (key, value) in proxy_env(proxy, ProxyUse::Auto) {
                    cmd.env(key, value);
                }
                cmd.args([
                    "install",
                    "--prefix",
                    &dir.to_string_lossy(),
                    "--no-audit",
                    "--no-fund",
                    &format!("{package}@{version}"),
                ]);
                run_to_completion(cmd, "npm install").await
            }
            Acquisition::Pypi {
                package, version, ..
            } => {
                emit(env, &format!("Installing {package}"), 0, 0);
                let venv = dir.join("venv");
                let mut create = runtimes::uv_command()?;
                // uv downloads a CPython build for the venv, so even this step
                // is network work that has to follow the proxy.
                for (key, value) in proxy_env(proxy, ProxyUse::Auto) {
                    create.env(key, value);
                }
                create.args(venv_args(&venv));
                run_to_completion(create, "uv venv").await?;

                let mut install = runtimes::uv_command()?;
                for (key, value) in proxy_env(proxy, ProxyUse::Auto) {
                    install.env(key, value);
                }
                install.args([
                    "pip",
                    "install",
                    "--python",
                    &venv_python(&venv).to_string_lossy(),
                    &format!("{package}=={version}"),
                ]);
                run_to_completion(install, "uv pip install").await
            }
            Acquisition::Remote { .. }
            | Acquisition::Suite { .. }
            | Acquisition::SelfHosted { .. } => not_hosted(entry),
            Acquisition::Binary {
                repo,
                version,
                assets,
                sha256,
                executable,
            } => {
                let triple = host_triple();
                let asset = assets.get(&triple).ok_or_else(|| {
                    format!("{} does not publish a build for {triple}", entry.name)
                })?;
                // Validation guarantees a checksum exists for every listed
                // asset, so this only fires on a catalog edited past it.
                let expected = sha256
                    .get(&triple)
                    .ok_or_else(|| format!("no checksum recorded for {triple}"))?;

                let url = format!("https://github.com/{repo}/releases/download/{version}/{asset}");
                let archive = dir.join(asset);
                self.download(
                    env,
                    &url,
                    &archive,
                    &format!("Downloading {}", entry.name),
                    proxy,
                )
                .await?;

                emit(env, "Verifying download", 0, 0);
                let actual = sha256_of(&archive).await?;
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(format!(
                        "checksum mismatch for {asset}: expected {expected}, got {actual}"
                    ));
                }

                emit(env, "Extracting", 0, 0);
                extract(&archive, dir)?;
                tokio::fs::remove_file(&archive).await.ok();

                let exe = dir.join(exe_name(executable));
                if !exe.is_file() {
                    return Err(format!(
                        "{} was not in the downloaded archive",
                        exe_name(executable)
                    ));
                }
                make_executable(&exe)?;
                Ok(())
            }
        }
    }

    /// Unpack a companion application's addon into a directory the user picked.
    ///
    /// Separate from `install()` because it is a different shape of operation:
    /// the destination is outside the app's own data directory, it targets a
    /// project rather than a server, and it is repeatable — a user with three
    /// Godot projects runs it three times. It reuses the same download,
    /// checksum and progress machinery, so a slow fetch shows the same bar and
    /// Cancel works the same way.
    ///
    /// The archive is unpacked into a staging directory we own and only
    /// `install_path` is copied across. A malicious archive therefore reaches
    /// no further than a temporary directory, whatever paths it claims to
    /// contain.
    pub async fn install_addon(
        &self,
        env: &InstallEnv,
        step: &AddonSpec<'_>,
        target: &Path,
        proxy: Option<&ProxyConfig>,
    ) -> Result<PathBuf, String> {
        self.reset_cancel().await;

        // The marker is what distinguishes "my Godot project" from a home
        // directory or a Downloads folder. Getting this wrong scatters an
        // addons/ tree somewhere the user will never find it.
        if !target.join(step.marker).is_file() {
            return Err(format!(
                "{} does not look like the right folder — it has no {}",
                target.display(),
                step.marker
            ));
        }

        let staging = target.join(format!(".haruspex-addon{STAGING_SUFFIX}"));
        let result = self.fetch_addon_into(env, step, &staging, proxy).await;
        let unpacked = match result {
            Ok(path) => path,
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                return Err(e);
            }
        };

        let dest = target.join(step.install_path);
        let outcome = async {
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
            }
            // Replaced wholesale rather than merged: a previous version's files
            // that this one dropped would otherwise stay behind and be loaded
            // by the editor alongside the new ones.
            let _ = tokio::fs::remove_dir_all(&dest).await;
            copy_dir(&unpacked, &dest)
        }
        .await;

        let _ = tokio::fs::remove_dir_all(&staging).await;
        outcome?;

        info!("mcp: installed addon into {}", dest.display());
        emit(env, "Installed", 1, 1);
        Ok(dest)
    }

    /// Download, verify and unpack, returning the path to `install_path`
    /// inside the staging directory.
    async fn fetch_addon_into(
        &self,
        env: &InstallEnv,
        step: &AddonSpec<'_>,
        staging: &Path,
        proxy: Option<&ProxyConfig>,
    ) -> Result<PathBuf, String> {
        let _ = tokio::fs::remove_dir_all(staging).await;
        tokio::fs::create_dir_all(staging)
            .await
            .map_err(|e| format!("could not create {}: {e}", staging.display()))?;

        let archive = staging.join("addon.zip");
        self.download(
            env,
            step.url,
            &archive,
            &format!("Downloading {}", step.label),
            proxy,
        )
        .await?;

        emit(env, "Verifying download", 0, 0);
        let actual = sha256_of(&archive).await?;
        if !actual.eq_ignore_ascii_case(step.sha256) {
            return Err(format!(
                "checksum mismatch for the {} addon: expected {}, got {actual}",
                step.label, step.sha256
            ));
        }

        emit(env, "Extracting", 0, 0);
        let unpacked = staging.join("unpacked");
        std::fs::create_dir_all(&unpacked)
            .map_err(|e| format!("could not create {}: {e}", unpacked.display()))?;
        extract(&archive, &unpacked)?;

        let source = unpacked.join(step.install_path);
        if !source.is_dir() {
            return Err(format!(
                "the downloaded archive does not contain {}",
                step.install_path
            ));
        }
        Ok(source)
    }

    /// Stream a URL to a file, emitting progress and honouring cancellation.
    async fn download(
        &self,
        env: &InstallEnv,
        url: &str,
        dest: &Path,
        stage: &str,
        proxy: Option<&ProxyConfig>,
    ) -> Result<(), String> {
        // Through the app's proxy, like every other outbound client. This is
        // our own egress, not a server's, so there is no per-server override to
        // consult — a user who routes their traffic through a proxy did not
        // mean "except when Haruspex fetches things for itself".
        let client = apply_proxy(reqwest::Client::builder(), proxy)?
            .build()
            .map_err(|e| format!("could not create an HTTP client: {e}"))?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("download failed: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("download failed with status {}", response.status()));
        }
        let total = response.content_length().unwrap_or(0);

        let mut last_emit = std::time::Instant::now();
        let downloaded = stream_to_file(response, dest, None, |downloaded| {
            if last_emit.elapsed().as_millis() >= 100 {
                emit(env, stage, downloaded, total);
                last_emit = std::time::Instant::now();
            }
            async move { !self.cancelled().await }
        })
        .await
        .map_err(|e| match e {
            DownloadError::Stopped => "Install cancelled".to_string(),
            DownloadError::Create(e) => format!("could not write {}: {e}", dest.display()),
            DownloadError::Read(e) => format!("download error: {e}"),
            DownloadError::Write(e) => format!("write error: {e}"),
            DownloadError::TooLarge(_) => unreachable!("no cap was set"),
        })?;
        emit(env, stage, downloaded, total);
        Ok(())
    }
}

/// `dir`, made if it isn't there yet.
fn ensure_dir(dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    Ok(dir.to_path_buf())
}

pub fn staging_dir(final_dir: &Path) -> PathBuf {
    let mut name = final_dir.as_os_str().to_os_string();
    name.push(STAGING_SUFFIX);
    PathBuf::from(name)
}

/// Copy a file the user picked into a server's directory, under the name the
/// catalog entry asked for.
///
/// Copied rather than referenced: the original is somewhere in the user's
/// Downloads folder and will be tidied away eventually, and a credentials file
/// that vanishes three weeks later produces a failure nobody connects to the
/// cleanup. The server directory is the one place whose lifetime we control.
pub async fn place_setup_file(
    servers_root: &Path,
    server_id: &str,
    source: &Path,
    filename: &str,
) -> Result<(), String> {
    // The name comes from the catalog, but a badly edited catalog must not be
    // able to write outside the server's own directory.
    place_setup_file_in(&servers_root.join(server_id), source, filename).await
}

/// `place_setup_file` against a resolved server directory.
async fn place_setup_file_in(dir: &Path, source: &Path, filename: &str) -> Result<(), String> {
    if !is_plain_filename(filename) {
        return Err(format!("'{filename}' is not a plain file name"));
    }
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    tokio::fs::copy(source, dir.join(filename))
        .await
        .map_err(|e| format!("could not copy {}: {e}", source.display()))?;
    Ok(())
}

/// The fields of a `SetupStep::Addon`, borrowed for the install call.
///
/// A struct rather than five positional `&str` parameters: that is exactly the
/// signature where a caller transposes `marker` and `install_path`, and the
/// mistake shows up as files in the wrong place on someone else's disk.
pub struct AddonSpec<'a> {
    pub label: &'a str,
    pub url: &'a str,
    pub sha256: &'a str,
    pub marker: &'a str,
    pub install_path: &'a str,
}

/// Recursively copy a directory tree.
///
/// Symlinks are refused rather than skipped or followed. An addon is plain
/// files; a link in one either escapes the destination when followed or leaves
/// a dangling entry when not, and both are worse than saying so.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("could not create {}: {e}", to.display()))?;
    let entries =
        std::fs::read_dir(from).map_err(|e| format!("could not read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("could not read {}: {e}", from.display()))?;
        let kind = entry
            .file_type()
            .map_err(|e| format!("could not stat {}: {e}", entry.path().display()))?;
        let dest = to.join(entry.file_name());
        if kind.is_symlink() {
            return Err(format!(
                "the archive contains a symbolic link ({}), which an addon should not",
                entry.file_name().to_string_lossy()
            ));
        } else if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), &dest)
                .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
        }
    }
    Ok(())
}

/// Remove a server's directory. Missing is success — uninstall is idempotent,
/// and a settings entry outliving its directory is exactly the state this is
/// called to clean up.
pub async fn uninstall(servers_root: &Path, server_id: &str) -> Result<(), String> {
    let dir = servers_root.join(server_id);
    let staging = staging_dir(&dir);
    let _ = tokio::fs::remove_dir_all(&staging).await;
    let _ = tokio::fs::remove_dir_all(super::update::previous_dir(&dir)).await;
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("could not remove {}: {e}", dir.display())),
    }
}

/// Build the spawn configuration for a configured server.
///
/// Both tiers land here. A tier-3 custom server is a program path the user
/// typed; a catalog server goes through [`catalog_spawn_config`]. Refusing a
/// server that is not startable here rather than at spawn time is what turns
/// "it did nothing" into "finish the setup first".
///
/// `toolchest_ca` is the authority accepted for the connected App Toolchest
/// (`autostart::SavedServers::toolchest_ca`), which the test browser trusts.
pub fn spawn_config_for(
    servers_root: &Path,
    config: &McpServerConfig,
    proxy: Option<&ProxyConfig>,
    toolchest_ca: Option<&str>,
) -> Result<SpawnConfig, String> {
    if !config.is_startable() {
        return Err(if config.enabled {
            format!("{} has not finished its setup", config.label)
        } else {
            format!("{} is turned off", config.label)
        });
    }
    let dir = servers_root.join(&config.id);
    // A catalog server's folder is made by installing it. A custom server's
    // isn't made by anything, and spawning in a folder that isn't there fails
    // as "No such file or directory", which reads as a missing program.
    if matches!(config.source, McpServerSource::Custom { .. }) {
        ensure_dir(&dir)?;
    }
    let mut spawn = build_spawn_config(&dir, config, proxy)?;
    if let Some(ca) = toolchest_ca.filter(|_| cfg!(target_os = "linux")) {
        trust_in_browser(&mut spawn, &dir, config, ca);
    }
    Ok(spawn)
}

/// Have the test browser trust `ca` ([`super::browser_trust`]). Without it
/// the browser still works, for everything but App Toolchest's addresses.
fn trust_in_browser(spawn: &mut SpawnConfig, dir: &Path, config: &McpServerConfig, ca: &str) {
    use super::browser_trust::{home_for, BROWSER_ENTRY};
    let is_browser = matches!(&config.source, McpServerSource::Catalog { entry_id } if entry_id == BROWSER_ENTRY);
    if !is_browser || spawn.env.iter().any(|(k, _)| k == "HOME") {
        return;
    }
    match home_for(dir, ca, std::env::home_dir().as_deref()) {
        Ok(home) => {
            let home = home.to_string_lossy().into_owned();
            spawn.env.push(("HOME".into(), home));
        }
        Err(e) => log::warn!("[mcp] the browser won't trust App Toolchest: {e}"),
    }
}

/// The same resolution, with the entry's own arguments replaced and the
/// startable check skipped.
///
/// Guided setup runs the installed program *before* setup is complete — that is
/// what a `command` step is — so the check that protects a normal start would
/// make the step that satisfies it impossible. And the entry's `command.args`
/// are for running the *server*; a setup step supplies its own, where an empty
/// list is meaningful (Google's auth step runs the program bare, which is what
/// triggers the browser flow).
pub fn setup_command_config(
    servers_root: &Path,
    config: &McpServerConfig,
    args: Vec<String>,
    proxy: Option<&ProxyConfig>,
) -> Result<SpawnConfig, String> {
    let get = |var: &str| std::env::var(var).ok();
    let args = expand_setup_args(args, || {
        blender_config_base(get).and_then(|base| newest_blender_addons(&base))
    });
    let mut spawn = setup_command_in(&servers_root.join(&config.id), config, args, proxy)?;
    add_desktop_session_env(&mut spawn.env, get);
    Ok(spawn)
}

/// A setup argument's stand-in for the newest Blender's own add-ons folder
/// ([`newest_blender_addons`]). Blender's add-on installer otherwise updates
/// whatever copy it finds first, which after a Blender upgrade is the old
/// version's folder: "installed", and never loaded by the Blender in use.
pub const BLENDER_ADDONS: &str = "$blender.addons";

/// `args` with [`BLENDER_ADDONS`] filled in. An argument that names it is
/// dropped when there is no Blender folder to name, so the program decides
/// as it would have.
fn expand_setup_args(
    args: Vec<String>,
    blender_addons: impl FnOnce() -> Option<PathBuf>,
) -> Vec<String> {
    if !args.iter().any(|a| a.contains(BLENDER_ADDONS)) {
        return args;
    }
    let addons = blender_addons();
    args.into_iter()
        .filter_map(|arg| match (&addons, arg.contains(BLENDER_ADDONS)) {
            (_, false) => Some(arg),
            (Some(dir), true) => Some(arg.replace(BLENDER_ADDONS, &dir.to_string_lossy())),
            (None, true) => None,
        })
        .collect()
}

/// Where Blender keeps a folder of settings for each version it has run.
fn blender_config_base(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |var: &str| get(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        Some(set("APPDATA")?.join("Blender Foundation").join("Blender"))
    } else if cfg!(target_os = "macos") {
        Some(set("HOME")?.join("Library/Application Support/Blender"))
    } else {
        let config = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
        Some(config.join("blender"))
    }
}

/// `scripts/addons` in the highest version folder under `base` (`4.2`,
/// `5.3`), compared as numbers so 5.10 comes after 5.9. `None` when Blender
/// has never run.
fn newest_blender_addons(base: &Path) -> Option<PathBuf> {
    let version = |name: &str| {
        let (major, minor) = name.split_once('.')?;
        Some((major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?))
    };
    std::fs::read_dir(base)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            version(&name).map(|v| (v, name))
        })
        .max()
        .map(|(_, name)| base.join(name).join("scripts").join("addons"))
}

/// What a setup command needs from the desktop session to open a browser or
/// find an app's config folder.
///
/// A setup step is a one-off the user started — a Google sign-in, an add-on
/// install — not a server, so the cleared environment that keeps servers
/// reproducible works against it: with no display, D-Bus or `PATH`, a sign-in
/// prints "browser opened" and xdg-open silently fails, and the user waits on a
/// URL they can't see. Only these pass through, and never over a value the
/// catalog set.
const DESKTOP_SESSION_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "BROWSER",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "DBUS_SESSION_BUS_ADDRESS",
    // Windows: `start` and the shell's file associations.
    "SystemRoot",
    "windir",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
];

/// What a catalog entry with `passDisplay` gets: X11's display and its
/// cookie, Wayland's socket and the folder it lives in. Enough for a headless
/// Chromium to open the GPU; the rest of the session stays out.
const DISPLAY_VARS: &[&str] = &[
    "DISPLAY",
    "XAUTHORITY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
];

fn add_desktop_session_env(env: &mut Vec<(String, String)>, get: impl Fn(&str) -> Option<String>) {
    add_vars(env, DESKTOP_SESSION_VARS, get);
}

/// Copy `vars` that are set and not empty, never over a value already there.
fn add_vars(env: &mut Vec<(String, String)>, vars: &[&str], get: impl Fn(&str) -> Option<String>) {
    for var in vars {
        if env.iter().any(|(k, _)| k == var) {
            continue;
        }
        if let Some(value) = get(var).filter(|v| !v.is_empty()) {
            env.push((var.to_string(), value));
        }
    }
}

/// `setup_command_config` against a resolved server directory: the server's
/// own spawn configuration with the catalog's trailing arguments swapped for
/// the setup step's.
fn setup_command_in(
    dir: &Path,
    config: &McpServerConfig,
    args: Vec<String>,
    proxy: Option<&ProxyConfig>,
) -> Result<SpawnConfig, String> {
    let mut spawn = build_spawn_config(dir, config, proxy)?;
    let entry_args = catalog_command_args(dir, config);
    spawn
        .args
        .truncate(spawn.args.len().saturating_sub(entry_args.len()));
    spawn.args.extend(args);
    Ok(spawn)
}

/// The trailing arguments `build_spawn_config` appended from the installed
/// entry.
fn catalog_command_args(dir: &Path, config: &McpServerConfig) -> Vec<String> {
    let McpServerSource::Catalog { entry_id } = &config.source else {
        return Vec::new();
    };
    installed_manifest(dir, entry_id)
        .map(|m| m.entry.command.args)
        .unwrap_or_default()
}

/// Refuse an installed version the current catalog entry blocks. Checked
/// against the current entry, not the installed one, because a release is
/// where an installed version is found to be unsafe.
fn refuse_blocked(
    current: Option<&CatalogEntry>,
    installed: &InstallManifest,
) -> Result<(), String> {
    match current.and_then(|e| e.blocked_reason(installed.version())) {
        Some(reason) => Err(format!("{BLOCKED_VERSION_PREFIX}{reason}")),
        None => Ok(()),
    }
}

/// The manifest of the server installed in `dir`, backfilled from the current
/// catalog entry when the install predates manifests.
fn installed_manifest(dir: &Path, entry_id: &str) -> Result<InstallManifest, String> {
    let catalog = super::catalog::load()?;
    manifest::load_or_backfill(dir, entry_id, catalog.entry(entry_id))
}

/// Compose a spawn configuration.
///
/// Takes the resolved server directory rather than an `AppHandle`, which is the
/// only thing it needed one for — so the whole of this, proxy variables
/// included, is testable without a running Tauri app.
fn build_spawn_config(
    dir: &Path,
    config: &McpServerConfig,
    proxy: Option<&ProxyConfig>,
) -> Result<SpawnConfig, String> {
    // What the server is told about the proxy, for the calls it makes on its
    // own account. Best effort by construction: whether it honours these is up
    // to whoever wrote it, so nothing downstream may treat it as a guarantee.
    let proxy_vars = proxy_env(proxy, config.proxy_use);
    match &config.source {
        // A remote server is not spawned at all. Reaching here means a caller
        // branched wrong, and saying so beats fabricating a command.
        McpServerSource::Remote { .. } => Err(format!(
            "{} is a remote server; there is nothing to launch on this machine",
            config.label
        )),
        McpServerSource::Custom { program, args } => {
            // A custom server has no catalog entry to declare an environment,
            // and inheriting ours would undo the guarantee in process.rs that a
            // server behaves the same everywhere. Its secret variables and the
            // proxy variables are composed rather than inherited, so they do
            // not breach that. A secret variable wins over a proxy one.
            let mut env = config.custom_env();
            for (key, value) in proxy_vars {
                if !env.iter().any(|(k, _)| *k == key) {
                    env.push((key, value));
                }
            }
            Ok(SpawnConfig {
                id: config.id.clone(),
                program: PathBuf::from(program),
                args: args.clone(),
                env,
                cwd: Some(dir.to_path_buf()),
            })
        }
        McpServerSource::Catalog { entry_id } => {
            // Launched from what was installed, not from the current entry: a
            // release that bumps the pin must not hand the old package a new
            // entry's arguments, and an entry that has left the catalog still
            // launches.
            let catalog = super::catalog::load()?;
            let current = catalog.entry(entry_id);
            let manifest = manifest::load_or_backfill(dir, entry_id, current)?;
            refuse_blocked(current, &manifest)?;
            write_command_files(dir, &manifest.entry)?;
            let mut spawn =
                catalog_spawn_config(dir, &manifest.entry, &config.id, &config.secrets)?;
            if manifest.entry.command.pass_display {
                add_vars(&mut spawn.env, DISPLAY_VARS, |var| std::env::var(var).ok());
            }
            // Appended after the entry's own environment so a catalog entry
            // that deliberately sets one of these keeps its value.
            for (key, value) in proxy_vars {
                if !spawn.env.iter().any(|(k, _)| *k == key) {
                    spawn.env.push((key, value));
                }
            }
            Ok(spawn)
        }
    }
}

/// Write the entry's `command.files` into the server directory, over whatever
/// is there: they are the entry's, rewritten on every start.
fn write_command_files(dir: &Path, entry: &CatalogEntry) -> Result<(), String> {
    for (name, contents) in &entry.command.files {
        // The catalog is checked on load, but a manifest is read off disk.
        if !is_plain_filename(name) || name == manifest::MANIFEST_FILE {
            return Err(format!("{}: refusing to write '{name}'", entry.id));
        }
        let path = dir.join(name);
        std::fs::write(&path, contents)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Build the spawn configuration for an installed catalog server.
///
/// This is where the acquisition kind stops mattering: all three produce an
/// absolute program path and an argument list, and nothing downstream needs to
/// know which one it came from.
pub fn catalog_spawn_config(
    dir: &Path,
    entry: &CatalogEntry,
    server_id: &str,
    secrets: &BTreeMap<String, String>,
) -> Result<SpawnConfig, String> {
    let (program, mut args) = match &entry.acquisition {
        // `node <entry point>`, never npm's `.bin` shim: the shim resolves its
        // own interpreter off `PATH`, and a `PATH` we do not control is how a
        // working install becomes a broken one on someone else's machine.
        Acquisition::Npm { bin, .. } => (
            runtimes::node_path()?,
            vec![dir
                .join("node_modules")
                .join(bin)
                .to_string_lossy()
                .to_string()],
        ),
        Acquisition::Pypi { entrypoint, .. } => (
            venv_bin(&dir.join("venv")).join(exe_name(entrypoint)),
            Vec::new(),
        ),
        Acquisition::Binary { executable, .. } => (dir.join(exe_name(executable)), Vec::new()),
        Acquisition::Remote { .. } | Acquisition::Suite { .. } | Acquisition::SelfHosted { .. } => {
            return Err(format!("{} runs elsewhere and is not spawned", entry.name))
        }
    };
    args.extend(entry.command.args.iter().cloned());

    let mut env = resolve_env(entry, secrets)?;
    substitute_server_dir(&mut env, dir);

    Ok(SpawnConfig {
        id: server_id.to_string(),
        program,
        args,
        env,
        cwd: Some(dir.to_path_buf()),
    })
}

/// Replace the `$serverDir` placeholder with the server's own directory.
///
/// A server that needs a config or credentials directory has to be told where
/// its one is, and the guided setup's `file` step writes into exactly that
/// place. Whole-value only, like `$secret.*`: a partial match would make a
/// literal path containing the token unrepresentable.
fn substitute_server_dir(env: &mut [(String, String)], dir: &Path) {
    for (_, value) in env.iter_mut() {
        if value == SERVER_DIR_PLACEHOLDER {
            *value = dir.to_string_lossy().to_string();
        }
    }
}

/// The Rust target triple this build runs on, matching the keys the catalog
/// uses for per-platform assets.
pub fn host_triple() -> String {
    // Composed rather than read from a build script: `TARGET` is only exposed
    // to build scripts, and the pieces are stable.
    let arch = std::env::consts::ARCH;
    match std::env::consts::OS {
        "linux" => format!("{arch}-unknown-linux-gnu"),
        "macos" => format!("{arch}-apple-darwin"),
        "windows" => format!("{arch}-pc-windows-msvc"),
        other => format!("{arch}-unknown-{other}"),
    }
}

fn venv_bin(venv: &Path) -> PathBuf {
    venv.join(if cfg!(windows) { "Scripts" } else { "bin" })
}

fn venv_python(venv: &Path) -> PathBuf {
    venv_bin(venv).join(exe_name("python"))
}

/// Arguments for creating a server's virtualenv.
///
/// `--relocatable` is load-bearing, not a tidiness flag. The venv is built in
/// the staging directory and renamed into place, and by default uv bakes the
/// path it was created at into every console script's shebang. The rename then
/// leaves an entry point whose interpreter does not exist — and that entry
/// point is precisely what `catalog_spawn_config` launches for a `pypi` server,
/// so every one of them fails to start with a bare "No such file or directory"
/// naming a file that is plainly there. Relocatable makes uv emit a shebang
/// that resolves `python` relative to the script instead.
fn venv_args(venv: &Path) -> Vec<String> {
    vec![
        "venv".to_string(),
        "--relocatable".to_string(),
        venv.to_string_lossy().to_string(),
    ]
}

fn emit(env: &InstallEnv, stage: &str, downloaded: u64, total: u64) {
    (env.progress)(DownloadProgress {
        downloaded,
        total,
        speed_bps: 0,
        stage: stage.to_string(),
    });
}

/// Run a runtime command, failing with its own output.
///
/// npm and uv say useful things on failure; swallowing them would leave the UI
/// with "install failed" and the user with nothing to act on.
async fn run_to_completion(mut cmd: tokio::process::Command, what: &str) -> Result<(), String> {
    let output = cmd
        .output()
        .await
        .map_err(|e| format!("{what} could not run: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let all: Vec<&str> = stderr.lines().collect();
    let tail = &all[all.len().saturating_sub(10)..];
    Err(format!("{what} failed: {}", tail.join(" | ")))
}

async fn sha256_of(path: &Path) -> Result<String, String> {
    crate::hash_util::sha256_file(path, |_| {})
        .await
        .map_err(|e| format!("could not read {}: {e}", path.display()))
}

/// Unpack a release asset. `.tar.gz` everywhere but Windows, `.zip` there.
fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    let name = archive.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") {
        let file = std::fs::File::open(archive).map_err(|e| format!("could not open zip: {e}"))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("bad zip: {e}"))?;
        zip.extract(dest)
            .map_err(|e| format!("could not extract zip: {e}"))
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        let file = std::fs::File::open(archive).map_err(|e| format!("could not open tar: {e}"))?;
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        tar.unpack(dest)
            .map_err(|e| format!("could not extract tar: {e}"))
    } else {
        Err(format!(
            "unsupported archive format: {}",
            archive.file_name().unwrap_or_default().to_string_lossy()
        ))
    }
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)
            .map_err(|e| format!("could not stat {}: {e}", path.display()))?
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms)
            .map_err(|e| format!("could not chmod {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Refuse a hosted entry: it is added as a remote server, with nothing to
/// install or spawn. Reaching here means a frontend bug, so the message
/// says what to do instead.
fn not_hosted(entry: &CatalogEntry) -> Result<(), String> {
    match entry.acquisition {
        Acquisition::Remote { .. } | Acquisition::Suite { .. } | Acquisition::SelfHosted { .. } => {
            Err(format!(
                "{} runs elsewhere: add it as a remote server, there is nothing to install",
                entry.name
            ))
        }
        _ => Ok(()),
    }
}

/// Run a setup command to completion in exactly the environment `spawn`
/// gives it, and fold both output streams into the answer.
pub async fn run_setup(spawn: &SpawnConfig) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(&spawn.program);
    cmd.args(&spawn.args);
    crate::process_util::apply_no_window(cmd.as_std_mut());
    cmd.env_clear();
    for (key, value) in &spawn.env {
        cmd.env(key, value);
    }
    if let Some(cwd) = &spawn.cwd {
        cmd.current_dir(cwd);
    }
    let output = cmd
        .output()
        .await
        .map_err(|e| format!("could not run {}: {e}", spawn.program.display()))?;

    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    let mut secrets = super::process::secret_values(&spawn.env);
    secrets.extend(crate::secrets::known_values());
    let text = haruspex_core::text_util::redact_secrets(&text, &secrets);
    if output.status.success() {
        Ok(text)
    } else if text.trim().is_empty() {
        Err(format!("the command exited with {}", output.status))
    } else {
        Err(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn the_host_triple_matches_the_keys_the_catalog_uses() {
        let triple = host_triple();
        // The bundled GitHub entry has to have an asset for whatever we are
        // built as, or this platform silently cannot install it.
        let catalog = super::super::catalog::load().unwrap();
        let entry = catalog.entry("github").unwrap();
        let Acquisition::Binary { assets, .. } = &entry.acquisition else {
            panic!("the GitHub entry is the binary-kind example");
        };
        assert!(
            assets.contains_key(&triple),
            "no GitHub asset for {triple}; assets are {:?}",
            assets.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_staging_directory_is_a_sibling_that_can_never_be_a_server_id() {
        let staging = staging_dir(Path::new("/data/mcp/servers/github"));
        assert_eq!(
            staging,
            PathBuf::from("/data/mcp/servers/github.installing")
        );
        assert!(
            !staging.ends_with("github"),
            "a rename into place must actually move it"
        );
    }

    #[test]
    fn the_virtualenv_is_created_relocatable_because_it_gets_renamed() {
        let args = venv_args(Path::new("/data/mcp/servers/blender.installing/venv"));
        assert!(
            args.iter().any(|a| a == "--relocatable"),
            "without this the rename into place breaks every console script's \
             shebang, and the console script is what we launch; got {args:?}"
        );
    }

    #[test]
    fn a_contained_relative_path_cannot_climb_out() {
        assert!(is_contained_relative("addons/godot_mcp"));
        assert!(is_contained_relative("addons"));
        // Each of these, joined to the directory the user picked, lands
        // somewhere they did not choose.
        assert!(!is_contained_relative("../addons"));
        assert!(!is_contained_relative("addons/../../etc"));
        assert!(!is_contained_relative("/etc/addons"));
        assert!(!is_contained_relative("./addons"));
        assert!(!is_contained_relative(""));
    }

    #[test]
    fn copying_an_addon_tree_keeps_its_shape() {
        let root = temp_dir("addon_copy");
        let from = root.join("from");
        std::fs::create_dir_all(from.join("handlers")).unwrap();
        std::fs::write(from.join("plugin.cfg"), b"[plugin]").unwrap();
        std::fs::write(from.join("handlers").join("editor.gd"), b"extends Node").unwrap();

        let to = root.join("to");
        copy_dir(&from, &to).unwrap();
        assert_eq!(std::fs::read(to.join("plugin.cfg")).unwrap(), b"[plugin]");
        assert!(to.join("handlers").join("editor.gd").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_an_archive_is_refused_rather_than_followed() {
        // Following one writes outside the destination; skipping it leaves a
        // silently incomplete addon. Neither is something to do quietly.
        let root = temp_dir("addon_symlink");
        let from = root.join("from");
        std::fs::create_dir_all(&from).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", from.join("sneaky.gd")).unwrap();

        let err = copy_dir(&from, &root.join("to")).expect_err("a link is not addon content");
        assert!(err.contains("symbolic link"), "got {err}");
    }

    #[test]
    fn an_unknown_archive_format_is_refused_rather_than_guessed_at() {
        let dir = temp_dir("mcp_extract");
        let bogus = dir.join("server.bin");
        std::fs::write(&bogus, b"not an archive").unwrap();
        let err = extract(&bogus, &dir).expect_err("we do not know how to unpack this");
        assert!(err.contains("unsupported archive format"), "got {err}");
    }

    #[test]
    fn a_zip_entry_cannot_write_outside_the_destination() {
        use std::io::Write;
        let root = temp_dir("mcp_zip_slip");
        let dest = root.join("unpacked");
        std::fs::create_dir_all(&dest).unwrap();
        let archive = root.join("server.zip");

        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("../escaped.txt", options).unwrap();
        zip.write_all(b"out").unwrap();
        zip.start_file("/absolute.txt", options).unwrap();
        zip.write_all(b"abs").unwrap();
        #[cfg(unix)]
        zip.add_symlink("link", "/etc", options).unwrap();
        zip.finish().unwrap();

        // Refusing the archive and sanitising the names are both safe; what
        // matters is that nothing lands beside or above the destination.
        let _ = extract(&archive, &dest);
        assert!(!root.join("escaped.txt").exists());
        assert!(!Path::new("/absolute.txt").exists());
        assert!(std::fs::symlink_metadata(dest.join("link")).is_err());
    }

    #[test]
    fn sha256_matches_a_known_value() {
        let dir = temp_dir("mcp_sha");
        let path = dir.join("payload");
        std::fs::write(&path, b"abc").unwrap();
        let digest = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(sha256_of(&path))
            .unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn custom_server(proxy_use: ProxyUse) -> McpServerConfig {
        McpServerConfig {
            id: "c1".into(),
            label: "Mine".into(),
            enabled: true,
            source: McpServerSource::Custom {
                program: "/usr/local/bin/srv".into(),
                args: vec!["--stdio".into()],
            },
            secrets: BTreeMap::new(),
            stored_secrets: None,
            tool_enabled: BTreeMap::new(),
            proxy_use,
            addon_projects: Vec::new(),
            setup_complete: true,
            access: Default::default(),
            shared: false,
            owner: None,
            sign_in_group: None,
            oauth_scopes: None,
        }
    }

    fn manual_proxy() -> ProxyConfig {
        ProxyConfig {
            mode: "manual".into(),
            url: "http://proxy:8080".into(),
            bypass: String::new(),
            password_ref: None,
        }
    }

    #[test]
    fn a_missing_server_folder_is_made() {
        let root = temp_dir("mcp_custom");
        let dir = root.join("c1");
        assert_eq!(ensure_dir(&dir).unwrap(), dir);
        assert!(dir.is_dir());
        // Already there is fine too.
        assert!(ensure_dir(&dir).is_ok());
    }

    #[test]
    fn a_custom_server_is_told_about_the_proxy_and_nothing_else() {
        // Phase 02's env_clear rule stands: a custom server has no catalog
        // entry to declare an environment, so the proxy variables are the
        // *only* thing it gets — and they are composed from our settings
        // rather than inherited from whatever shell launched the app.
        let spawn = build_spawn_config(
            Path::new("/data/mcp/servers/c1"),
            &custom_server(ProxyUse::Auto),
            Some(&manual_proxy()),
        )
        .unwrap();
        assert!(spawn
            .env
            .iter()
            .any(|(k, v)| k == "HTTPS_PROXY" && v == "http://proxy:8080"));
        assert!(spawn.env.iter().any(|(k, _)| k == "NO_PROXY"));
        assert!(
            spawn
                .env
                .iter()
                .all(|(k, _)| k.to_uppercase().contains("PROXY")),
            "nothing but proxy variables should reach a custom server: {:?}",
            spawn.env
        );
    }

    #[test]
    fn a_server_set_to_never_is_told_nothing_about_the_proxy() {
        let spawn = build_spawn_config(
            Path::new("/data/mcp/servers/c1"),
            &custom_server(ProxyUse::Never),
            Some(&manual_proxy()),
        )
        .unwrap();
        assert!(spawn.env.is_empty());
    }

    #[test]
    fn a_catalog_entrys_own_environment_wins_over_the_proxy_variables() {
        // An entry that deliberately sets one of these names knows something we
        // do not; appending must not overwrite it.
        let catalog = super::super::catalog::load().unwrap();
        let blender = catalog.entry("blender").unwrap();
        let mut spawn = catalog_spawn_config(
            Path::new("/data/mcp/servers/b1"),
            blender,
            "b1",
            &BTreeMap::new(),
        )
        .unwrap();
        spawn
            .env
            .push(("HTTPS_PROXY".into(), "http://declared".into()));

        let before = spawn.env.len();
        for (key, value) in proxy_env(Some(&manual_proxy()), ProxyUse::Auto) {
            if !spawn.env.iter().any(|(k, _)| *k == key) {
                spawn.env.push((key, value));
            }
        }
        assert_eq!(
            spawn.env.iter().filter(|(k, _)| k == "HTTPS_PROXY").count(),
            1,
            "the declared value must not be duplicated or replaced"
        );
        assert!(spawn.env.len() > before, "the rest should still be added");
    }

    #[test]
    fn the_server_directory_placeholder_is_substituted_whole() {
        let mut env = vec![
            ("CREDS".to_string(), SERVER_DIR_PLACEHOLDER.to_string()),
            ("MODE".to_string(), "stdio".to_string()),
            // A literal that merely mentions the token stays literal, the same
            // rule `$secret.*` follows.
            ("NOTE".to_string(), "under $serverDir/creds".to_string()),
        ];
        substitute_server_dir(&mut env, Path::new("/data/mcp/servers/x"));
        assert_eq!(env[0].1, "/data/mcp/servers/x");
        assert_eq!(env[1].1, "stdio");
        assert_eq!(env[2].1, "under $serverDir/creds");
    }

    #[test]
    fn the_google_entry_asks_for_its_own_directory() {
        // The file step writes gcp-oauth.keys.json into the server directory,
        // so the server has to be told where that is or it will look in the
        // process's cwd and find nothing.
        let catalog = super::super::catalog::load().unwrap();
        let entry = catalog.entry("google-workspace").unwrap();
        assert_eq!(
            entry
                .command
                .env
                .get("GDRIVE_CREDS_DIR")
                .map(String::as_str),
            Some(SERVER_DIR_PLACEHOLDER)
        );
    }

    #[test]
    fn a_venv_layout_differs_per_platform_but_resolves_consistently() {
        let venv = Path::new("/srv/mcp/servers/x/venv");
        let bin = venv_bin(venv);
        if cfg!(windows) {
            assert!(bin.ends_with("Scripts"));
            assert!(venv_python(venv).ends_with("python.exe"));
        } else {
            assert!(bin.ends_with("bin"));
            assert!(venv_python(venv).ends_with("python"));
        }
    }

    #[test]
    fn a_setup_file_name_is_one_plain_component() {
        for ok in ["credentials.json", ".env", "a..b"] {
            assert!(is_plain_filename(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../x", "a/b", "/etc/passwd", "a/"] {
            assert!(!is_plain_filename(bad), "{bad}");
        }
        #[cfg(windows)]
        for bad in ["a\\b", "C:\\x", "C:x"] {
            assert!(!is_plain_filename(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_setup_file_is_copied_into_the_server_dir_and_nowhere_else() {
        let root = temp_dir("mcp_place");
        let source = root.join("picked.json");
        std::fs::write(&source, b"{}").unwrap();
        let dir = root.join("servers").join("s1");

        place_setup_file_in(&dir, &source, "credentials.json")
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.join("credentials.json")).unwrap(), b"{}");

        let err = place_setup_file_in(&dir, &source, "../escaped.json")
            .await
            .unwrap_err();
        assert!(err.contains("not a plain file name"), "{err}");
        assert!(!root.join("servers").join("escaped.json").exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_the_test_browser_gets_a_home_that_trusts_app_toolchest() {
        let root = tempfile::tempdir().unwrap();
        let ca = crate::app_toolchest::test_support::Authority::new().pem();
        let home = |entry: &str, env: &[(&str, &str)]| {
            let config: McpServerConfig = serde_json::from_value(serde_json::json!({
                "id": "s1", "label": "S", "enabled": true, "setupComplete": true,
                "source": { "kind": "catalog", "entryId": entry }
            }))
            .unwrap();
            let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string()));
            let mut spawn = SpawnConfig {
                id: "s1".into(),
                program: "node".into(),
                args: Vec::new(),
                env: env.collect(),
                cwd: None,
            };
            trust_in_browser(&mut spawn, root.path(), &config, &ca);
            let home = spawn.env.into_iter().find(|(k, _)| k == "HOME");
            home.map(|(_, v)| v)
        };
        let own = home("playwright", &[]).unwrap();
        assert!(Path::new(&own).starts_with(root.path()));
        assert!(Path::new(&own).join(".pki/nssdb/cert9.db").is_file());
        assert_eq!(home("github", &[]), None);
        assert_eq!(home("playwright", &[("HOME", "/x")]).unwrap(), "/x");
    }

    #[test]
    fn a_blocked_install_is_refused_with_a_marker_the_frontend_can_read() {
        let mut current = super::super::catalog::load()
            .unwrap()
            .entry("playwright")
            .unwrap()
            .clone();
        let installed_version = current.acquisition.version().to_string();
        let dir = tempfile::tempdir().unwrap();
        let installed = InstallManifest::for_install(dir.path(), &current).unwrap();
        assert_eq!(refuse_blocked(Some(&current), &installed), Ok(()));

        current.blocked_versions = vec![super::super::catalog::BlockedVersion {
            version: installed_version,
            reason: "Runs any page's script.".into(),
        }];
        assert_eq!(
            refuse_blocked(Some(&current), &installed),
            Err("BLOCKED_VERSION:Runs any page's script.".to_string())
        );
        // An entry that left the catalog cannot block anything.
        assert_eq!(refuse_blocked(None, &installed), Ok(()));
    }

    #[test]
    fn a_catalog_server_launches_from_what_was_installed() {
        // The installed entry differs from every current one: a release bumped
        // the pin and moved the entry point, or dropped the entry entirely.
        let dir = tempfile::tempdir().unwrap();
        let mut entry = super::super::catalog::load()
            .unwrap()
            .entry("playwright")
            .unwrap()
            .clone();
        entry.acquisition = Acquisition::Npm {
            package: "@playwright/mcp".into(),
            version: "0.0.1".into(),
            bin: "@playwright/mcp/old-cli.js".into(),
        };
        entry.command.args = vec!["--old-flag".into()];
        InstallManifest::for_install(dir.path(), &entry)
            .unwrap()
            .write(dir.path())
            .unwrap();

        for entry_id in ["playwright", "no-longer-in-the-catalog"] {
            let mut config = custom_server(ProxyUse::Never);
            config.source = McpServerSource::Catalog {
                entry_id: entry_id.into(),
            };
            let spawn = build_spawn_config(dir.path(), &config, None).unwrap();
            assert!(
                spawn.args[0].ends_with("old-cli.js"),
                "{entry_id}: {:?}",
                spawn.args
            );
            assert_eq!(spawn.args[1..], ["--old-flag".to_string()], "{entry_id}");
            assert_eq!(
                catalog_command_args(dir.path(), &config),
                ["--old-flag".to_string()]
            );
        }
    }

    #[test]
    fn a_start_writes_the_installed_entrys_files_over_old_ones() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = super::super::catalog::load()
            .unwrap()
            .entry("playwright")
            .unwrap()
            .clone();
        entry.command.files = BTreeMap::from([("cfg.json".into(), "{\"a\":1}".into())]);
        InstallManifest::for_install(dir.path(), &entry)
            .unwrap()
            .write(dir.path())
            .unwrap();
        std::fs::write(dir.path().join("cfg.json"), "edited").unwrap();

        let mut config = custom_server(ProxyUse::Never);
        config.source = McpServerSource::Catalog {
            entry_id: "playwright".into(),
        };
        build_spawn_config(dir.path(), &config, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("cfg.json")).unwrap(),
            "{\"a\":1}"
        );
    }

    #[test]
    fn a_command_file_never_leaves_the_server_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = super::super::catalog::load()
            .unwrap()
            .entry("playwright")
            .unwrap()
            .clone();
        for name in ["../x.json", manifest::MANIFEST_FILE] {
            entry.command.files = BTreeMap::from([(name.to_string(), "x".into())]);
            assert!(write_command_files(dir.path(), &entry).is_err(), "{name}");
        }
    }

    #[test]
    fn a_setup_command_swaps_the_catalog_arguments_for_the_steps() {
        let mut config = custom_server(ProxyUse::Auto);
        config.source = McpServerSource::Catalog {
            entry_id: "github".into(),
        };
        config.secrets = BTreeMap::from([("token".into(), "ghp_x".into())]);
        let dir = Path::new("/data/mcp/servers/c1");
        let server = build_spawn_config(dir, &config, None).unwrap();
        assert_eq!(server.args.last().map(String::as_str), Some("stdio"));

        let setup =
            setup_command_in(dir, &config, vec!["auth".into(), "login".into()], None).unwrap();
        assert_eq!(setup.program, server.program);
        assert_eq!(setup.env, server.env);
        let mut expected = server.args[..server.args.len() - 1].to_vec();
        expected.extend(["auth".to_string(), "login".to_string()]);
        assert_eq!(setup.args, expected);
    }

    #[test]
    fn blender_addons_go_to_the_newest_version_not_an_old_copy() {
        let base = tempfile::tempdir().unwrap();
        // An old install in 5.2 (what the add-on installer would update), a
        // newer Blender in 5.3 and 5.10, and folders that aren't versions.
        let old = base.path().join("5.2/scripts/addons");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("blender_mcp.py"), "# old").unwrap();
        for dir in ["5.3/extensions", "5.10", "5.9", "config", "6.x"] {
            std::fs::create_dir_all(base.path().join(dir)).unwrap();
        }
        std::fs::write(base.path().join("7.0"), "a file, not a version").unwrap();
        assert_eq!(
            newest_blender_addons(base.path()),
            Some(base.path().join("5.10").join("scripts").join("addons"))
        );
        let none = tempfile::tempdir().unwrap();
        assert_eq!(newest_blender_addons(none.path()), None);
        assert_eq!(newest_blender_addons(&none.path().join("missing")), None);
    }

    #[test]
    fn the_blender_addons_argument_is_filled_in_or_left_out() {
        let args = || {
            vec![
                "install-addon".to_string(),
                format!("--addons-dir={BLENDER_ADDONS}"),
            ]
        };
        assert_eq!(
            expand_setup_args(args(), || Some(PathBuf::from("/b/5.3/scripts/addons"))),
            ["install-addon", "--addons-dir=/b/5.3/scripts/addons"]
        );
        assert_eq!(expand_setup_args(args(), || None), ["install-addon"]);
        // Nothing is looked up for a step that doesn't ask.
        assert_eq!(
            expand_setup_args(vec!["auth".into()], || panic!("looked up")),
            ["auth"]
        );
    }

    #[test]
    fn blenders_settings_folder_is_where_each_system_keeps_it() {
        let get = |pairs: &'static [(&'static str, &'static str)]| {
            move |var: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == var)
                    .map(|(_, v)| v.to_string())
            }
        };
        let found = blender_config_base(get(&[
            ("HOME", "/home/me"),
            ("APPDATA", r"C:\Users\me\AppData\Roaming"),
        ]));
        let want = if cfg!(windows) {
            PathBuf::from(r"C:\Users\me\AppData\Roaming")
                .join("Blender Foundation")
                .join("Blender")
        } else if cfg!(target_os = "macos") {
            PathBuf::from("/home/me/Library/Application Support/Blender")
        } else {
            PathBuf::from("/home/me/.config/blender")
        };
        assert_eq!(found, Some(want));
        if cfg!(target_os = "linux") {
            assert_eq!(
                blender_config_base(get(&[("HOME", "/home/me"), ("XDG_CONFIG_HOME", "/cfg")])),
                Some(PathBuf::from("/cfg/blender"))
            );
        }
        assert_eq!(blender_config_base(get(&[])), None);
    }

    #[test]
    fn blenders_install_step_asks_for_the_newest_addons_folder() {
        let catalog = super::super::catalog::load().unwrap();
        let entry = catalog.entry("blender").unwrap();
        let args = entry
            .setup
            .iter()
            .find_map(|s| match s {
                super::super::catalog::SetupStep::Command { args, .. } => Some(args.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(args[0], "install-addon");
        assert!(args.iter().any(|a| a.contains(BLENDER_ADDONS)), "{args:?}");
    }

    #[tokio::test]
    async fn a_stored_secret_reaches_the_spawned_servers_environment() {
        let mut config = custom_server(ProxyUse::Auto);
        config.id = "spawn-stored".into();
        config.source = McpServerSource::Catalog {
            entry_id: "github".into(),
        };
        config.secrets = BTreeMap::from([("token".into(), String::new())]);
        config.stored_secrets = Some(vec!["token".into()]);
        crate::secrets::seed_for_test(
            &super::super::server_config::secret_store_key(&config.id, "token"),
            "ghp_stored",
        );
        let dir = Path::new("/data/mcp/servers/spawn-stored");
        let spawn = build_spawn_config(dir, &config.resolved().await.unwrap(), None).unwrap();
        assert!(
            spawn.env.iter().any(|(_, v)| v == "ghp_stored"),
            "{:?}",
            spawn.env.iter().map(|(k, _)| k).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn a_custom_server_gets_its_stored_secret_variables() {
        let mut config = custom_server(ProxyUse::Auto);
        config.id = "custom-env".into();
        config.secrets = BTreeMap::from([("env:API_KEY".into(), String::new())]);
        config.stored_secrets = Some(vec!["env:API_KEY".into()]);
        crate::secrets::seed_for_test(
            &super::super::server_config::secret_store_key(&config.id, "env:API_KEY"),
            "sk_custom",
        );
        let dir = Path::new("/data/mcp/servers/custom-env");
        let spawn = build_spawn_config(dir, &config.resolved().await.unwrap(), None).unwrap();
        assert_eq!(
            spawn.env,
            vec![("API_KEY".to_string(), "sk_custom".to_string())]
        );
    }

    #[test]
    fn a_setup_command_gets_the_desktop_session_without_overriding_the_catalog() {
        let mut env = vec![("HOME".to_string(), "/data/mcp/servers/x".to_string())];
        add_desktop_session_env(&mut env, |var| match var {
            "HOME" => Some("/home/me".into()),
            "DISPLAY" => Some(":0".into()),
            "WAYLAND_DISPLAY" => Some(String::new()),
            "AWS_SECRET_ACCESS_KEY" => Some("leak".into()),
            _ => None,
        });
        assert_eq!(
            env,
            vec![
                ("HOME".to_string(), "/data/mcp/servers/x".to_string()),
                ("DISPLAY".to_string(), ":0".to_string()),
            ]
        );
    }
}

#[cfg(test)]
mod addon_tests {
    use super::*;
    use crate::test_util::temp_dir;

    /// The real archive, unpacked the way `install_addon` unpacks it.
    ///
    /// Ignored by default because it needs the network; run it when the pinned
    /// release changes. It is the only check that the catalog's checksum and
    /// `installPath` actually describe what GitHub serves — every other test
    /// here would pass just as happily against a made-up archive.
    #[test]
    #[ignore = "needs the network"]
    fn the_pinned_godot_addon_matches_the_catalog() {
        let catalog = super::super::catalog::load().unwrap();
        let entry = catalog.entry("godot").unwrap();
        let (url, sha256, install_path) = entry
            .setup
            .iter()
            .find_map(|s| match s {
                super::super::catalog::SetupStep::Addon {
                    url,
                    sha256,
                    install_path,
                    ..
                } => Some((url.clone(), sha256.clone(), install_path.clone())),
                _ => None,
            })
            .expect("godot installs an addon");

        let dir = temp_dir("addon_live");
        let archive = dir.join("addon.zip");

        let status = std::process::Command::new("curl")
            .args(["-sL", "--fail", "-o"])
            .arg(&archive)
            .arg(&url)
            .status()
            .expect("curl");
        assert!(status.success(), "could not fetch {url}");

        let actual = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(sha256_of(&archive))
            .unwrap();
        assert_eq!(
            actual, sha256,
            "the pinned release no longer hashes to this"
        );

        let unpacked = dir.join("unpacked");
        std::fs::create_dir_all(&unpacked).unwrap();
        extract(&archive, &unpacked).unwrap();
        assert!(
            unpacked.join(&install_path).join("plugin.cfg").is_file(),
            "{install_path}/plugin.cfg is what Godot loads"
        );
    }
}
