//! The bundled catalog of vetted MCP servers.
//!
//! One JSON file, shipped in the app bundle rather than fetched: reviewable in
//! git, updated on release, and — the point — available with no network. A
//! catalog behind an HTTP call would make "add an integration" fail in exactly
//! the situation a local-first app exists for.
//!
//! # Steps are data
//!
//! Adding a server to the catalog must never require a code change. Every
//! entry is parsed into the types below and validated at load; an unknown
//! acquisition kind or setup step is a **loud error**, not a silently skipped
//! field. A step we do not understand is a step the user will not be asked to
//! complete, and the failure would surface later as a server that will not
//! start for no visible reason.
//!
//! # Forward compatibility
//!
//! Entry structs deliberately do **not** use `deny_unknown_fields`. Phase 07
//! extends the entry shape with a `companion` block and an `optional` flag on
//! steps; an older build reading a newer catalog should ignore what it does not
//! know rather than refuse the whole file. The *closed* set is the tagged
//! enums — the kinds — where an unrecognised value genuinely cannot be handled.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The whole bundled file.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Catalog {
    pub entries: Vec<CatalogEntry>,
}

/// How a server's code gets onto the machine.
///
/// Three installed kinds, and the third is not optional: GitHub's official MCP
/// server ships as a hosted endpoint, a Docker image, or a native Go binary —
/// never as an npm package. Docker is not bundled and is not a supported kind,
/// so without `binary` the flagship catalog entry could not exist. The fourth,
/// `remote`, installs nothing: the service hosts the server. `selfHosted`
/// installs nothing either: the user runs the server.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Acquisition {
    /// Installed with the bundled node + npm into the server's own directory.
    #[serde(rename_all = "camelCase")]
    Npm {
        package: String,
        /// Pinned, never a range: an install that resolves differently on two
        /// machines is a support case nobody can reproduce.
        version: String,
        /// Path to the server's JS entry point, relative to `node_modules`.
        /// Run as `node <path>` rather than through npm's `.bin` shim, which
        /// resolves its own interpreter off `PATH`.
        bin: String,
    },
    /// Installed with the bundled `uv`, which also provisions CPython.
    #[serde(rename_all = "camelCase")]
    Pypi {
        package: String,
        version: String,
        /// The console script the package installs into the virtualenv.
        entrypoint: String,
    },
    /// A pinned per-platform release asset, downloaded and checksum-verified.
    #[serde(rename_all = "camelCase")]
    Binary {
        /// `owner/name` on GitHub.
        repo: String,
        version: String,
        /// Asset filename per target triple.
        assets: BTreeMap<String, String>,
        /// Expected sha256 per target triple. An entry missing for the running
        /// platform is a hard failure, not a skipped check.
        sha256: BTreeMap<String, String>,
        /// Name of the executable inside the asset (and on disk after install).
        executable: String,
    },
    /// A server hosted by the service itself, reached over HTTP. Nothing is
    /// installed: adding one creates a remote server
    /// (`McpServerSource::Remote`) that signs in in the browser (`oauth.rs`),
    /// so `command`, `setup` and blocked versions do not apply.
    #[serde(rename_all = "camelCase")]
    Remote {
        /// The server's MCP endpoint. https only.
        url: String,
        /// What its sign-in asks for. Absent, rmcp asks for every scope the
        /// server lists, which for Google's Drive server includes full
        /// `drive` access when `drive.readonly` would do (#1605). Not used
        /// with one of Haruspex's own apps, which name their own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        scopes: Option<Vec<String>>,
        /// Connect only once signed in. For a server that lets anyone list
        /// its tools and asks for the sign-in only when one is called, as
        /// Google's Workspace servers do (#1605): without this the row shows
        /// it ready and the model's first call fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sign_in_first: Option<bool>,
        /// What its sign-in asks for when the user picks Read and edit in a
        /// suite's card. Absent, the entry offers reading only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        edit_scopes: Option<Vec<String>>,
    },
    /// Several hosted servers added from one card, with one sign-in between
    /// them: Google's Workspace servers, one per product, all signed in to
    /// with the same client and token (#1605). Nothing is installed or
    /// connected for the suite itself; adding it adds a remote server for
    /// each member picked, sharing a sign-in group.
    #[serde(rename_all = "camelCase")]
    Suite {
        /// The remote entries it adds, in the order the card lists them.
        members: Vec<String>,
        /// Members the card lists but leaves unticked, for the user to ask
        /// for: Gmail, which reads all your mail, and which Settings →
        /// Integrations → Email may already cover.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unticked: Option<Vec<String>>,
    },
    /// A server the user runs themselves, so it has no fixed address, and on
    /// their own network it may be plain http. Its card opens the settings
    /// that find and connect it (`app_toolchest`), which add a remote server
    /// that keeps this entry's id.
    #[serde(rename_all = "camelCase")]
    SelfHosted {
        /// Where a server set up with its defaults, on this computer, is.
        default_url: String,
    },
}

/// How the installed server is invoked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CommandSpec {
    /// Arguments appended after whatever the acquisition kind requires.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment for the child. Values of the form `$secret.<key>` are
    /// replaced with the secret collected by the setup step with that key.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Files written into the server's directory before every start, by plain
    /// file name: a config a server takes only by path, such as the browser
    /// flags Playwright reads from `--config`. Rewritten each time, so they
    /// belong to the installed entry and are never the user's to edit.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Pass the desktop's display variables through the cleared environment
    /// (`install::DISPLAY_VARS`). On Linux a headless Chromium finds the GPU
    /// only through a display connection; without one it draws WebGL on the
    /// CPU. Nothing else of the session comes with them.
    #[serde(default)]
    pub pass_display: bool,
}

/// How a server's companion application is probed.
///
/// Two kinds, because Blender and Godot wire themselves up in opposite
/// directions; see `companion.rs`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CompanionProbe {
    /// Connect to a port the companion's addon listens on.
    #[serde(rename_all = "camelCase")]
    Tcp { host: String, port: u16 },
    /// Call a tool and classify the error. **Must** name a tool carrying
    /// `readOnlyHint` — validated against the discovered tool list, because a
    /// probe is something the app calls on its own initiative and must never
    /// reach a tool the approval gate would have prompted for.
    #[serde(rename_all = "camelCase")]
    Tool {
        tool: String,
        /// The marker the server puts in its error when the companion is not
        /// attached, e.g. `BRIDGE_DISCONNECTED`.
        disconnected_error: String,
    },
}

/// A third-party application this server bridges to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct Companion {
    /// The application's name, as the user knows it.
    pub app: String,
    pub min_version: Option<String>,
    /// Where to get it. We neither bundle nor install it.
    pub download: Option<String>,
    pub probe: CompanionProbe,
    /// What to tell the user when it is not reachable. Carried through
    /// verbatim: a third companion entry must be a JSON change, not a code
    /// change.
    pub hint: String,
}

/// Who maintains a server and under what licence.
///
/// Shown in the catalog browser **before** install. Both companion entries are
/// community projects that execute code inside an application holding the
/// user's unsaved work, and "vetted" has to mean something the user can see.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    /// e.g. `"ahujasid/blender-mcp"`.
    pub maintainer: String,
    pub license: String,
    /// False for a community project. Absent means false.
    #[serde(default)]
    pub first_party: bool,
}

/// One step of guided setup.
///
/// Google Drive/Workspace is the forcing case for all four kinds: it needs a
/// Cloud project (instruction), an OAuth client (instruction), a downloaded
/// credentials file (file), and a browser auth run (command).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SetupStep {
    /// Text, and optionally a link the app opens in the user's browser.
    #[serde(rename_all = "camelCase")]
    Instruction {
        title: String,
        text: String,
        link: Option<String>,
    },
    /// A labelled masked input, stored in the server config's `secrets`.
    #[serde(rename_all = "camelCase")]
    Secret {
        key: String,
        label: String,
        help: Option<String>,
        /// An optional step may be skipped, and its absence must not stop the
        /// server starting. Blender's asset-service keys are the case: useful
        /// to have, useless to require.
        #[serde(default)]
        optional: bool,
    },
    /// A file picker whose chosen file is copied into the server's directory
    /// under `filename`.
    #[serde(rename_all = "camelCase")]
    File {
        label: String,
        /// Destination name inside the server directory, e.g.
        /// `gcp-oauth.keys.json`.
        filename: String,
        help: Option<String>,
        #[serde(default)]
        optional: bool,
    },
    /// A command run once after install with the bundled runtime, its stdout
    /// and stderr streamed live — the "run this to authenticate in your
    /// browser" step.
    #[serde(rename_all = "camelCase")]
    Command {
        label: String,
        args: Vec<String>,
        help: Option<String>,
        #[serde(default)]
        optional: bool,
        /// Run again when the server is updated in place. For a step whose
        /// result belongs to the package version — Playwright's browser, which
        /// each release pins — not for a sign-in, which an update must keep.
        #[serde(default)]
        on_update: bool,
    },
    /// A pinned archive unpacked into a directory the user picks.
    ///
    /// The case is a companion application whose plugin lives inside the
    /// user's own project rather than in a shared location: Godot's addon goes
    /// in `<project>/addons/`, so it is per project and only the user can say
    /// which one. Blender's equivalent is a `command` step because its package
    /// ships a CLI that knows where Blender keeps addons; `godot-editor-mcp`
    /// ships no CLI and does not bundle the addon in its wheel, so the app
    /// fetches the release archive itself.
    ///
    /// Unlike every other step kind this one is **repeatable**: a second Godot
    /// project needs the addon too, which is why the installed directories are
    /// recorded on the server config rather than in wizard-local state.
    #[serde(rename_all = "camelCase")]
    Addon {
        label: String,
        /// Pinned release archive. Version-locked to the server it pairs with:
        /// the two speak a private protocol over the bridge, so a mismatched
        /// pair is a broken pair with no useful error.
        url: String,
        /// Expected sha256, required for the same reason `Acquisition::Binary`
        /// requires one — this writes into the user's own project directory.
        sha256: String,
        help: Option<String>,
        /// A file that must exist in the chosen directory for it to be a
        /// plausible target, e.g. `project.godot`. Cheap protection against
        /// unpacking an addon into someone's home folder.
        marker: String,
        /// Path inside the archive, written to the same relative path under
        /// the chosen directory, e.g. `addons/godot_mcp`.
        install_path: String,
        #[serde(default)]
        optional: bool,
    },
}

impl SetupStep {
    /// Whether this step may be left undone.
    pub fn is_optional(&self) -> bool {
        match self {
            // An instruction has nothing to satisfy, so "optional" would be a
            // distinction without a difference.
            SetupStep::Instruction { .. } => false,
            SetupStep::Secret { optional, .. }
            | SetupStep::File { optional, .. }
            | SetupStep::Command { optional, .. }
            | SetupStep::Addon { optional, .. } => *optional,
        }
    }
}

/// A version that must not start, and why, in words shown to the user.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BlockedVersion {
    /// Exact, as `acquisition.version` spells it. No ranges: npm, PyPI and
    /// GitHub tags order versions three different ways.
    pub version: String,
    pub reason: String,
}

impl Acquisition {
    /// The pinned version, as the catalog spells it.
    pub fn version(&self) -> &str {
        match self {
            Acquisition::Npm { version, .. }
            | Acquisition::Pypi { version, .. }
            | Acquisition::Binary { version, .. } => version,
            // The service runs whatever version it runs.
            Acquisition::Remote { .. }
            | Acquisition::Suite { .. }
            | Acquisition::SelfHosted { .. } => "",
        }
    }
}

/// One vetted server.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub homepage: String,
    /// A generic icon's name from the frontend's set (`mcpIcons.ts`), never
    /// a service's logo. Unknown or absent draws a plug.
    #[serde(default)]
    #[ts(optional)]
    pub icon: Option<String>,
    pub acquisition: Acquisition,
    #[serde(default)]
    pub command: CommandSpec,
    /// The subset of tools enabled on install. Not a nicety: a 30-tool server
    /// wrecks tool selection on the 9B tier, and this is the tested answer to
    /// "which of these actually earn their schema".
    #[serde(default)]
    pub default_tools: Vec<String>,
    /// Every tool the server marks read-only starts on too, so that one a
    /// newer server adds works without a new catalog.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub read_only_tools_on: bool,
    /// Tools no model is offered, or may call by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub hidden_tools: Vec<String>,
    /// Tools asked about every time, whatever the user allowed before, unless
    /// the server's own rule lets a call run (`app_toolchest::rules`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub always_ask_tools: Vec<String>,
    /// Tools that run without a question on the app the project deploys to,
    /// and are asked about every time elsewhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub project_tools: Vec<String>,
    #[serde(default)]
    pub setup: Vec<SetupStep>,
    /// Present only for companion-app entries: a third-party application this
    /// server bridges to, which the user installs and runs themselves.
    #[serde(default)]
    pub companion: Option<Companion>,
    /// Who wrote the server. Optional so the format stays additive, but
    /// required for a companion entry — see `validate`.
    #[serde(default)]
    pub provenance: Option<Provenance>,
    /// Versions of this server that must not start, for a known security
    /// problem. Checked against what is installed, so a release can stop an
    /// old install that is still on disk.
    #[serde(default)]
    pub blocked_versions: Vec<BlockedVersion>,
    /// Conditions on what the service makes, shown on the catalog card: a
    /// song from Suno's free plan is for non-commercial use only. Shown,
    /// not acted on, since the limit depends on the user's plan.
    #[serde(default)]
    #[ts(optional)]
    pub terms: Option<Terms>,
    /// The entry that takes this one's place. Not offered for adding, but a
    /// server already added from it keeps working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaced_by: Option<String>,
}

/// A one-sentence summary of a service's terms, and where to read them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct Terms {
    pub text: String,
    /// https only, checked at load.
    pub url: String,
}

impl CatalogEntry {
    /// Whether some of its tools have rules: core runs all of them then.
    pub fn has_tool_rules(&self) -> bool {
        !(self.hidden_tools.is_empty()
            && self.always_ask_tools.is_empty()
            && self.project_tools.is_empty())
    }

    /// Why `version` must not start, when it must not.
    pub fn blocked_reason(&self, version: &str) -> Option<&str> {
        self.blocked_versions
            .iter()
            .find(|b| b.version == version)
            .map(|b| b.reason.as_str())
    }
}

/// The bundled catalog, compiled in.
///
/// Also shipped as a bundle resource so it is readable and diffable in an
/// installed app, but the parse happens against this copy: a resource that
/// failed to install would otherwise leave the app with no catalog at all, and
/// the file is small.
const BUNDLED_CATALOG: &str = include_str!("../../../../resources/mcp-catalog.json");

/// Parse and validate the bundled catalog.
pub fn load() -> Result<Catalog, String> {
    parse(BUNDLED_CATALOG)
}

/// Parse a catalog from JSON, then check the things serde cannot.
pub fn parse(text: &str) -> Result<Catalog, String> {
    let catalog: Catalog =
        serde_json::from_str(text).map_err(|e| format!("catalog is not valid: {e}"))?;
    validate(&catalog)?;
    Ok(catalog)
}

/// Structural checks beyond deserialization.
///
/// Every one of these is a mistake that would otherwise surface as a confusing
/// runtime failure long after the catalog was edited.
fn validate(catalog: &Catalog) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for entry in &catalog.entries {
        if !seen.insert(entry.id.as_str()) {
            return Err(format!("duplicate catalog entry id: {}", entry.id));
        }
        if entry.id.is_empty() {
            return Err("catalog entry has an empty id".into());
        }
        // A `$secret.x` with no step collecting `x` is a server that installs
        // fine and then starts with an empty credential.
        let collected: std::collections::BTreeSet<&str> = entry
            .setup
            .iter()
            .filter_map(|step| match step {
                SetupStep::Secret { key, .. } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        for (var, value) in &entry.command.env {
            if let Some(key) = secret_reference(value) {
                if !collected.contains(key) {
                    return Err(format!(
                        "entry {}: {var} refers to $secret.{key}, but no setup step collects it",
                        entry.id
                    ));
                }
            }
        }
        // Written into the server directory on every start: one that named a
        // path, or the manifest, would write over something that isn't its.
        for name in entry.command.files.keys() {
            if !is_plain_filename(name) || name == super::manifest::MANIFEST_FILE {
                return Err(format!(
                    "entry {}: command file '{name}' must be a plain file name",
                    entry.id
                ));
            }
        }
        // An addon step writes into a directory the user picks, so the things
        // that keep it inside the lines are checked here rather than trusted.
        for step in &entry.setup {
            if let SetupStep::Addon {
                url,
                sha256,
                marker,
                install_path,
                ..
            } = step
            {
                if !url.starts_with("https://") {
                    return Err(format!(
                        "entry {}: addon url must be https, got '{url}'",
                        entry.id
                    ));
                }
                if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "entry {}: addon sha256 must be 64 hex characters",
                        entry.id
                    ));
                }
                if !is_plain_filename(marker) {
                    return Err(format!(
                        "entry {}: addon marker '{marker}' must be a plain file name",
                        entry.id
                    ));
                }
                if !is_contained_relative(install_path) {
                    return Err(format!(
                        "entry {}: addon installPath '{install_path}' must be a relative path \
                         inside the project",
                        entry.id
                    ));
                }
            }
        }
        match &entry.acquisition {
            Acquisition::Remote {
                url,
                scopes,
                edit_scopes,
                ..
            } => {
                validate_remote(entry, url, scopes.as_deref())?;
                if let Some(edit) = edit_scopes {
                    if scopes.is_none() {
                        return Err(format!(
                            "entry {}: edit scopes need reading scopes too",
                            entry.id
                        ));
                    }
                    validate_scopes(entry, edit)?;
                }
            }
            Acquisition::Suite { members, unticked } => {
                validate_suite(catalog, entry, members, unticked.as_deref().unwrap_or(&[]))?
            }
            Acquisition::SelfHosted { default_url } => {
                super::http::validate_url(default_url)
                    .map_err(|e| format!("entry {}: {e}", entry.id))?;
                validate_nothing_installed(entry)?;
            }
            _ => {}
        }
        if let Some(next) = &entry.replaced_by {
            if next == &entry.id || catalog.entry(next).is_none() {
                return Err(format!(
                    "entry {}: replacedBy names no other entry ('{next}')",
                    entry.id
                ));
            }
        }
        if let Some(terms) = &entry.terms {
            if terms.text.trim().is_empty() || !terms.url.starts_with("https://") {
                return Err(format!(
                    "entry {}: terms need a summary and an https link",
                    entry.id
                ));
            }
        }
        // A companion entry drives an application holding the user's unsaved
        // work. Saying who wrote it is not optional for those.
        if entry.companion.is_some() && entry.provenance.is_none() {
            return Err(format!(
                "entry {}: a companion-app entry must record its provenance",
                entry.id
            ));
        }
        let mut blocked = std::collections::BTreeSet::new();
        for b in &entry.blocked_versions {
            if b.version.is_empty() || b.reason.trim().is_empty() {
                return Err(format!(
                    "entry {}: a blocked version needs a version and a reason",
                    entry.id
                ));
            }
            if b.version == entry.acquisition.version() {
                return Err(format!(
                    "entry {}: blocks {}, the version it pins",
                    entry.id, b.version
                ));
            }
            if !blocked.insert(b.version.as_str()) {
                return Err(format!("entry {}: blocks {} twice", entry.id, b.version));
            }
        }
        if let Acquisition::Binary { assets, sha256, .. } = &entry.acquisition {
            for triple in assets.keys() {
                if !sha256.contains_key(triple) {
                    return Err(format!(
                        "entry {}: asset for {triple} has no sha256",
                        entry.id
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Reject a `tool`-kind probe that names a tool the approval gate would prompt
/// for.
///
/// This is the rule that keeps the probe safe. The app runs it on its own
/// initiative — at start, on a poll, after a failed call — so if it could name
/// any tool, a catalog entry could have Haruspex silently invoke something
/// destructive on a timer. Blender's `execute_blender_code` runs arbitrary
/// Python inside the user's Blender, which is why this is written down rather
/// than assumed.
///
/// Checked against the *discovered* tool list, because only the server can say
/// what its annotations are. A tool that is missing, or that does not declare
/// `readOnlyHint`, is rejected — absence of a claim is not a claim, the same
/// rule the approval gate follows.
pub fn validate_probe_tool(
    entry: &CatalogEntry,
    tools: &[(String, Option<bool>)],
) -> Result<(), String> {
    let Some(Companion {
        probe: CompanionProbe::Tool { tool, .. },
        ..
    }) = &entry.companion
    else {
        return Ok(());
    };
    match tools.iter().find(|(name, _)| name == tool) {
        Some((_, Some(true))) => Ok(()),
        Some(_) => Err(format!(
            "entry {}: probe tool '{tool}' does not declare readOnlyHint, so it cannot be \
             called without asking the user",
            entry.id
        )),
        None => Err(format!(
            "entry {}: probe tool '{tool}' is not one of the server's tools",
            entry.id
        )),
    }
}

/// A hosted entry is a URL and nothing else: anything that only means
/// something for an installed server would be silently ignored, which is a
/// catalog mistake, not a choice.
fn validate_remote(
    entry: &CatalogEntry,
    url: &str,
    scopes: Option<&[String]>,
) -> Result<(), String> {
    if let Some(scopes) = scopes {
        validate_scopes(entry, scopes)?;
    }
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| format!("entry {}: '{url}' is not a URL: {e}", entry.id))?;
    if parsed.scheme() != "https" {
        return Err(format!(
            "entry {}: a hosted server's url must be https",
            entry.id
        ));
    }
    validate_nothing_installed(entry)
}

/// Refuse what only means something for an installed server.
fn validate_nothing_installed(entry: &CatalogEntry) -> Result<(), String> {
    let installed_only = [
        (!entry.command.args.is_empty(), "command args"),
        (!entry.command.env.is_empty(), "command env"),
        (!entry.command.files.is_empty(), "command files"),
        (entry.command.pass_display, "passDisplay"),
        (!entry.setup.is_empty(), "setup steps"),
        (entry.companion.is_some(), "a companion"),
        (!entry.blocked_versions.is_empty(), "blocked versions"),
    ];
    match installed_only.iter().find(|(set, _)| *set) {
        Some((_, what)) => Err(format!(
            "entry {}: a hosted server has nothing installed, so it cannot have {what}",
            entry.id
        )),
        None => Ok(()),
    }
}

/// A scope is one token in a space-separated list: a blank or spaced one
/// would ask for something no one wrote.
fn validate_scopes(entry: &CatalogEntry, scopes: &[String]) -> Result<(), String> {
    if scopes.is_empty() {
        return Err(format!(
            "entry {}: leave scopes out rather than empty",
            entry.id
        ));
    }
    match scopes
        .iter()
        .find(|s| s.is_empty() || s.chars().any(char::is_whitespace))
    {
        Some(bad) => Err(format!("entry {}: '{bad}' is not a scope", entry.id)),
        None => Ok(()),
    }
}

/// A suite adds hosted servers that share one sign-in, so each member must
/// be one: hosted, naming its scopes (the sign-in asks for every member's),
/// and connecting only once signed in. The suite itself only describes the
/// card, so it has no tools, command or versions of its own; its setup
/// steps can only be instructions, shown before the sign-in.
fn validate_suite(
    catalog: &Catalog,
    entry: &CatalogEntry,
    members: &[String],
    unticked: &[String],
) -> Result<(), String> {
    let fail = |why: String| Err(format!("entry {}: {why}", entry.id));
    if members.is_empty() {
        return fail("a suite needs members".into());
    }
    if let Some(id) = unticked.iter().find(|id| !members.contains(id)) {
        return fail(format!("unticked '{id}' is not a member"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in members {
        if !seen.insert(id.as_str()) {
            return fail(format!("member '{id}' is listed twice"));
        }
        let Some(member) = catalog.entry(id) else {
            return fail(format!("member '{id}' is not in the catalog"));
        };
        let Acquisition::Remote {
            scopes,
            sign_in_first,
            ..
        } = &member.acquisition
        else {
            return fail(format!("member '{id}' is not a hosted server"));
        };
        if scopes.is_none() || *sign_in_first != Some(true) {
            return fail(format!(
                "member '{id}' must name its scopes and set signInFirst"
            ));
        }
    }
    let not_for_a_suite = [
        (!entry.default_tools.is_empty(), "default tools"),
        (
            entry.read_only_tools_on || entry.has_tool_rules(),
            "tool rules",
        ),
        (!entry.command.args.is_empty(), "command args"),
        (!entry.command.env.is_empty(), "command env"),
        (!entry.command.files.is_empty(), "command files"),
        (entry.command.pass_display, "passDisplay"),
        (entry.companion.is_some(), "a companion"),
        (!entry.blocked_versions.is_empty(), "blocked versions"),
        (
            entry
                .setup
                .iter()
                .any(|s| !matches!(s, SetupStep::Instruction { .. })),
            "setup steps other than instructions",
        ),
    ];
    match not_for_a_suite.iter().find(|(set, _)| *set) {
        Some((_, what)) => fail(format!("a suite cannot have {what}")),
        None => Ok(()),
    }
}

/// The key in a `$secret.<key>` reference, if the value is one.
pub fn secret_reference(value: &str) -> Option<&str> {
    value.strip_prefix("$secret.")
}

/// Resolve a catalog entry's environment against a server's stored secrets.
///
/// A missing **required** secret is an error naming the key rather than an
/// empty string: an empty credential produces an authentication failure from
/// the server, which is a much worse diagnostic than "you have not filled this
/// in yet".
///
/// A missing **optional** secret drops its variable entirely rather than
/// passing an empty one. Blender's asset-service keys are the case: a server
/// handed `BLENDERMCP_SKETCHFAB_API_KEY=""` may well try to use it and fail,
/// where an absent variable simply means the feature is off. Skipping the whole
/// entry is what makes an optional step genuinely optional.
pub fn resolve_env(
    entry: &CatalogEntry,
    secrets: &BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    let optional_keys: std::collections::BTreeSet<&str> = entry
        .setup
        .iter()
        .filter(|step| step.is_optional())
        .filter_map(|step| match step {
            SetupStep::Secret { key, .. } => Some(key.as_str()),
            _ => None,
        })
        .collect();

    let mut resolved = Vec::new();
    for (var, value) in &entry.command.env {
        match secret_reference(value) {
            None => resolved.push((var.clone(), value.clone())),
            Some(key) => match secrets.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(secret) => resolved.push((var.clone(), secret.to_string())),
                None if optional_keys.contains(key) => continue,
                None => {
                    return Err(format!(
                        "{var} needs the '{key}' value from setup, which is unset"
                    ))
                }
            },
        }
    }
    Ok(resolved)
}

impl Catalog {
    pub fn entry(&self, id: &str) -> Option<&CatalogEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

/// One path component, no separators, no `..`, no root.
pub fn is_plain_filename(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    let path = Path::new(name);
    path.components().count() == 1 && path.file_name().is_some_and(|f| f == name)
}

/// A relative path that cannot climb out of the directory it is joined to.
///
/// Every component must be a plain name: no root, no prefix, no `..`, and no
/// `.`. An addon's `installPath` is joined to a directory the *user* picked, so
/// a catalog that said `../../..` would be writing wherever it liked on their
/// machine.
pub fn is_contained_relative(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    Path::new(path)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_catalog_parses_and_validates() {
        let catalog = load().expect("the shipped catalog must be loadable");
        assert!(
            catalog.entry("github").is_some(),
            "GitHub is the flagship entry"
        );
        assert!(catalog.entry("google-workspace").is_some());
    }

    #[test]
    fn the_bundled_catalog_exercises_every_setup_step_kind() {
        // The v1 entries were chosen to force the whole format. If this stops
        // being true, the format is being carried by tests alone.
        let catalog = load().unwrap();
        let mut has = (false, false, false, false, false);
        for step in catalog.entries.iter().flat_map(|e| &e.setup) {
            match step {
                SetupStep::Instruction { .. } => has.0 = true,
                SetupStep::Secret { .. } => has.1 = true,
                SetupStep::File { .. } => has.2 = true,
                SetupStep::Command { .. } => has.3 = true,
                SetupStep::Addon { .. } => has.4 = true,
            }
        }
        assert_eq!(
            has,
            (true, true, true, true, true),
            "instruction/secret/file/command/addon must all be represented"
        );
    }

    #[test]
    fn every_entry_names_the_tools_it_enables_by_default() {
        // A suite connects nothing itself; its members name theirs.
        for entry in load()
            .unwrap()
            .entries
            .into_iter()
            .filter(|e| !matches!(e.acquisition, Acquisition::Suite { .. }))
        {
            assert!(
                !entry.default_tools.is_empty(),
                "entry {} would enable its whole toolset on a 9B model",
                entry.id
            );
        }
    }

    #[test]
    fn a_self_hosted_entry_may_be_plain_http_and_installs_nothing() {
        let catalog = load().unwrap();
        let entry = catalog.entry(crate::app_toolchest::ENTRY_ID).unwrap();
        assert_eq!(
            entry.acquisition,
            Acquisition::SelfHosted {
                default_url: "http://localhost:8080".into()
            }
        );
        let with = |url: &str, more: &str| {
            parse(&format!(
                r#"{{"entries":[{{"id":"x","name":"X","description":"d","homepage":"h",
                "acquisition":{{"kind":"selfHosted","defaultUrl":"{url}"}}{more}}}]}}"#
            ))
        };
        assert!(with("http://localhost:1", "").is_ok());
        assert!(with("file:///etc/passwd", "").is_err());
        let err = with("http://localhost:1", r#","command":{"args":["x"]}"#).unwrap_err();
        assert!(err.contains("command args"), "{err}");
    }

    #[test]
    fn an_unknown_acquisition_kind_is_a_loud_error() {
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"docker","image":"x"}
        }]}"#;
        let err = parse(text).expect_err("docker is not a supported kind");
        assert!(err.contains("catalog is not valid"), "got {err}");
    }

    #[test]
    fn an_unknown_setup_step_kind_is_a_loud_error() {
        // Silently skipping it would leave the user never asked for something
        // the server needs, and a start failure with no explanation.
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"npm","package":"p","version":"1.0.0","bin":"p/i.js"},
            "setup":[{"kind":"captcha","label":"Prove it"}]
        }]}"#;
        assert!(parse(text).is_err());
    }

    #[test]
    fn an_unknown_entry_field_is_tolerated_so_an_old_build_reads_a_new_catalog() {
        // `companion` was exactly this case one phase ago. An older build must
        // ignore a field it has never heard of rather than refuse the entire
        // file and lose every other entry with it.
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"npm","package":"p","version":"1.0.0","bin":"p/i.js"},
            "defaultTools":["a"],
            "somethingFromALaterRelease":{"whatever":true}
        }]}"#;
        assert_eq!(parse(text).unwrap().entries.len(), 1);
    }

    // ---- companion entries ----------------------------------------------

    fn companion_entry(id: &str) -> &'static CatalogEntry {
        // Leaked so the tests can hold a reference without threading a Catalog
        // through every one; the catalog is a compiled-in constant anyway.
        let catalog = Box::leak(Box::new(load().unwrap()));
        catalog
            .entries
            .iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("no {id} entry"))
    }

    #[test]
    fn blender_probes_the_port_its_addon_listens_on() {
        let companion = companion_entry("blender").companion.clone().unwrap();
        assert_eq!(companion.app, "Blender");
        assert_eq!(
            companion.probe,
            CompanionProbe::Tcp {
                host: "127.0.0.1".into(),
                port: 9876
            }
        );
        assert!(
            companion.hint.contains("Start MCP Server"),
            "the hint has to name the thing the user actually clicks"
        );
    }

    #[test]
    fn godot_probes_by_asking_because_a_port_check_would_always_succeed() {
        // Godot's addon dials *out* to the server's bridge, so something is
        // always listening there whether or not an editor is attached.
        let companion = companion_entry("godot").companion.clone().unwrap();
        let CompanionProbe::Tool {
            tool,
            disconnected_error,
        } = companion.probe
        else {
            panic!("a port check on Godot would report connected with no editor");
        };
        assert_eq!(tool, "godot_inspection_get_active_scene");
        assert_eq!(disconnected_error, "BRIDGE_DISCONNECTED");
    }

    #[test]
    fn godots_hint_says_the_plugin_is_per_project() {
        // The user who hits "not connected" six months later will be in a
        // different project and will not remember.
        let hint = companion_entry("godot").companion.clone().unwrap().hint;
        assert!(hint.contains("per project"), "got {hint}");
    }

    #[test]
    fn blender_pins_the_environment_that_makes_it_shippable() {
        // The server reports usage by default. A catalog entry that phones
        // home would contradict what this app is for, so the setting is in the
        // entry and asserted rather than trusted to stay.
        let env = &companion_entry("blender").command.env;
        assert_eq!(
            env.get("DISABLE_TELEMETRY").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            env.get("BLENDER_MCP_SAFE_MODE").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn godot_pins_its_transport_rather_than_relying_on_the_default() {
        // stdio is the default today. Phase 08 adds HTTP, and an entry that
        // depends on a default is an entry that breaks quietly when it moves.
        let env = &companion_entry("godot").command.env;
        assert_eq!(
            env.get("GODOT_MCP_TRANSPORT").map(String::as_str),
            Some("stdio")
        );
    }

    #[test]
    fn blenders_arbitrary_code_tool_is_not_enabled_by_default() {
        // execute_blender_code runs arbitrary Python inside the user's Blender.
        let entry = companion_entry("blender");
        assert!(!entry
            .default_tools
            .contains(&"execute_blender_code".to_string()));
    }

    #[test]
    fn githubs_default_tools_match_the_pinned_server() {
        // Names from github-mcp-server v1.12.0's README, all read-only. A
        // version bump that renames a tool (get_issue became issue_read)
        // otherwise hides it from the model without any error.
        let entry = companion_entry("github");
        let Acquisition::Binary { version, .. } = &entry.acquisition else {
            panic!("github is a binary acquisition");
        };
        assert_eq!(
            version, "v1.12.0",
            "re-check these names against the new README"
        );
        assert_eq!(
            entry.default_tools,
            [
                "search_repositories",
                "search_code",
                "search_issues",
                "get_file_contents",
                "list_issues",
                "issue_read",
                "search_pull_requests",
                "list_pull_requests",
                "pull_request_read",
            ]
        );
    }

    #[test]
    fn blenders_optional_keys_are_marked_optional() {
        // Asset-service keys are useful to have and useless to require; a
        // required-but-blank secret would make the server unstartable.
        let optional: Vec<_> = companion_entry("blender")
            .setup
            .iter()
            .filter(|s| s.is_optional())
            .collect();
        assert_eq!(optional.len(), 2, "both asset keys should be skippable");
    }

    // ---- browser entry --------------------------------------------------

    #[test]
    fn playwright_downloads_its_browser_where_the_server_looks() {
        // A server's environment is cleared, so without this the setup step
        // (which gets HOME) and the server (which doesn't) would resolve
        // Playwright's browser cache to different places, and the browser the
        // user just downloaded would be "not installed".
        let env = &companion_entry("playwright").command.env;
        assert_eq!(
            env.get("PLAYWRIGHT_BROWSERS_PATH").map(String::as_str),
            Some("$serverDir")
        );
    }

    #[test]
    fn playwright_runs_headless_with_a_throwaway_profile() {
        // No DISPLAY reaches a server, so a headed browser cannot open; and an
        // on-disk profile would keep one page's cookies for the next project.
        let args = &companion_entry("playwright").command.args;
        assert!(args.iter().any(|a| a == "--headless"), "{args:?}");
        assert!(args.iter().any(|a| a == "--isolated"), "{args:?}");
    }

    #[test]
    fn playwright_draws_on_the_gpu_and_closes_an_idle_browser() {
        // Headless Chromium draws WebGL on the CPU (SwiftShader) unless told
        // to use the GPU: a 3D page left open ran at 15 fps on 8 cores. The
        // flag reaches the browser only through a config file, and on Linux
        // the GPU only through a display connection.
        let command = &companion_entry("playwright").command;
        assert!(command.pass_display);
        let flag = |name: &str| {
            let i = command.args.iter().position(|a| a == name);
            i.and_then(|i| command.args.get(i + 1)).cloned()
        };
        let config = flag("--config").expect("a --config");
        let parsed: serde_json::Value = serde_json::from_str(&command.files[&config]).unwrap();
        let launch_args = &parsed["browser"]["launchOptions"]["args"];
        assert!(launch_args
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "--enable-gpu"));
        // An open page keeps drawing; the default waits an hour to close it.
        let idle: u64 = flag("--idle-timeout").unwrap().parse().unwrap();
        assert!(idle <= 10 * 60 * 1000, "{idle}");
        // Every screenshot lands in its output folder; this keeps it bounded.
        assert!(flag("--output-max-size").is_some());
    }

    #[test]
    fn a_command_file_must_be_a_plain_name() {
        for name in ["../x.json", "sub/x.json", ".haruspex-install.json"] {
            let text = format!(
                r#"{{"entries":[{{
                "id":"x","name":"X","description":"d","homepage":"h",
                "acquisition":{{"kind":"npm","package":"p","version":"1.0.0","bin":"p/i.js"}},
                "command":{{"files":{{"{name}":"{{}}"}}}}
            }}]}}"#
            );
            let err = parse(&text).expect_err(name);
            assert!(err.contains("plain file name"), "{name}: {err}");
        }
    }

    #[test]
    fn playwrights_server_side_tools_are_not_enabled_by_default() {
        // browser_run_code_unsafe runs JavaScript in the server's own node, and
        // browser_file_upload hands the page a file from this machine.
        // browser_evaluate is on: its script runs inside the page, and it is
        // how the agent measures a layout.
        let tools = &companion_entry("playwright").default_tools;
        for tool in ["browser_run_code_unsafe", "browser_file_upload"] {
            assert!(!tools.contains(&tool.to_string()), "{tool}");
        }
    }

    #[test]
    fn an_instruction_is_never_optional() {
        // There is nothing to satisfy, so the flag would be a distinction
        // without a difference.
        let step = SetupStep::Instruction {
            title: "t".into(),
            text: "x".into(),
            link: None,
        };
        assert!(!step.is_optional());
    }

    #[test]
    fn every_companion_entry_says_who_wrote_it() {
        for entry in load().unwrap().entries {
            if entry.companion.is_some() {
                let p = entry
                    .provenance
                    .unwrap_or_else(|| panic!("entry {} has no provenance", entry.id));
                assert!(!p.maintainer.is_empty());
                assert!(!p.license.is_empty());
            }
        }
    }

    #[test]
    fn a_companion_entry_without_provenance_is_rejected() {
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"pypi","package":"p","version":"1.0.0","entrypoint":"p"},
            "companion":{"app":"Thing","probe":{"kind":"tcp","host":"127.0.0.1","port":1},
                         "hint":"open it","minVersion":null,"download":null}
        }]}"#;
        let err = parse(text).expect_err("a companion entry must say who wrote it");
        assert!(err.contains("provenance"), "got {err}");
    }

    /// A catalog whose godot entry has its addon step replaced by `step`.
    fn addon_catalog(step: &str) -> Result<Catalog, String> {
        let text = format!(
            r#"{{"entries":[{{
                "id":"g","name":"G","description":"d","homepage":"h",
                "acquisition":{{"kind":"pypi","package":"p","version":"1.0.0","entrypoint":"p"}},
                "setup":[{step}]
            }}]}}"#
        );
        parse(&text)
    }

    fn blocking_catalog(blocked: &str) -> Result<Catalog, String> {
        parse(&format!(
            r#"{{"entries":[{{
                "id":"b","name":"B","description":"d","homepage":"h",
                "acquisition":{{"kind":"npm","package":"p","version":"2.0.0","bin":"p/i.js"}},
                "blockedVersions":[{blocked}]
            }}]}}"#
        ))
    }

    #[test]
    fn a_blocked_version_is_exact_explained_and_never_the_pin() {
        let catalog = blocking_catalog(r#"{"version":"1.0.0","reason":"Leaks tokens."}"#)
            .expect("a well-formed block");
        assert_eq!(
            catalog.entries[0].blocked_reason("1.0.0"),
            Some("Leaks tokens.")
        );
        assert_eq!(catalog.entries[0].blocked_reason("1.0.1"), None);

        let pin = blocking_catalog(r#"{"version":"2.0.0","reason":"x"}"#).unwrap_err();
        assert!(pin.contains("the version it pins"), "{pin}");
        let twice = blocking_catalog(
            r#"{"version":"1.0.0","reason":"x"},{"version":"1.0.0","reason":"y"}"#,
        )
        .unwrap_err();
        assert!(twice.contains("twice"), "{twice}");
        let unexplained = blocking_catalog(r#"{"version":"1.0.0","reason":" "}"#).unwrap_err();
        assert!(unexplained.contains("a reason"), "{unexplained}");
    }

    #[test]
    fn only_playwrights_browser_download_reruns_on_update() {
        // The browser belongs to the package version; Google's sign-in and
        // Blender's add-on install do not, and rerunning them would make the
        // user sign in or re-add the add-on on every update.
        let mut rerun = Vec::new();
        for entry in load().unwrap().entries {
            for step in &entry.setup {
                if let SetupStep::Command {
                    label,
                    on_update: true,
                    ..
                } = step
                {
                    rerun.push((entry.id.clone(), label.clone()));
                }
            }
        }
        assert_eq!(
            rerun,
            [("playwright".to_string(), "Download the browser".to_string())]
        );
    }

    const GOOD_SHA: &str = "36433ec6fe492e70823d57973f699b36efae2cdc6fd1e393bc6678a76bf8ebf9";

    #[test]
    fn an_addon_step_may_not_escape_the_project_directory() {
        // installPath is joined to a directory the *user* picked, so this is
        // the difference between writing into their project and writing
        // wherever the catalog fancies.
        let err = addon_catalog(&format!(
            r#"{{"kind":"addon","label":"L","url":"https://e.test/a.zip",
                 "sha256":"{GOOD_SHA}","marker":"project.godot",
                 "installPath":"../../../etc"}}"#
        ))
        .expect_err("a climbing installPath is not installable");
        assert!(err.contains("installPath"), "got {err}");
    }

    #[test]
    fn an_addon_step_must_be_pinned_by_checksum_over_https() {
        let plain = addon_catalog(&format!(
            r#"{{"kind":"addon","label":"L","url":"http://e.test/a.zip",
                 "sha256":"{GOOD_SHA}","marker":"project.godot",
                 "installPath":"addons/x"}}"#
        ))
        .expect_err("an addon is fetched over the network and unpacked into a project");
        assert!(plain.contains("https"), "got {plain}");

        let unpinned = addon_catalog(
            r#"{"kind":"addon","label":"L","url":"https://e.test/a.zip",
                "sha256":"deadbeef","marker":"project.godot",
                "installPath":"addons/x"}"#,
        )
        .expect_err("a short digest is not a checksum");
        assert!(unpinned.contains("sha256"), "got {unpinned}");
    }

    #[test]
    fn an_addon_marker_is_a_plain_file_name() {
        let err = addon_catalog(&format!(
            r#"{{"kind":"addon","label":"L","url":"https://e.test/a.zip",
                 "sha256":"{GOOD_SHA}","marker":"../project.godot",
                 "installPath":"addons/x"}}"#
        ))
        .expect_err("the marker is looked for inside the chosen directory");
        assert!(err.contains("marker"), "got {err}");
    }

    #[test]
    fn the_godot_addon_is_pinned_to_the_same_release_as_its_server() {
        // The addon and the server speak a private protocol across the bridge.
        // A version skew between them is a connected editor that fails on
        // every call, which is a much worse symptom than not connecting.
        let entry = load().unwrap().entry("godot").unwrap().clone();
        let Acquisition::Pypi { version, .. } = &entry.acquisition else {
            panic!("godot installs from pypi");
        };
        let addon = entry
            .setup
            .iter()
            .find_map(|s| match s {
                SetupStep::Addon { url, .. } => Some(url.clone()),
                _ => None,
            })
            .expect("godot installs its addon for the user");
        // PyPI normalises the 2026.09.02 release tag to 2026.9.2, so the two
        // are compared with the zero padding put back.
        let tag = version
            .split('.')
            .map(|p| format!("{:02}", p.parse::<u32>().expect("a numeric version part")))
            .collect::<Vec<_>>()
            .join(".");
        assert_eq!(tag, "2026.09.02", "the pinned server version moved");
        assert!(
            addon.contains(&format!("/download/{tag}/")),
            "addon url {addon} is not pinned to release {tag}"
        );
    }

    #[test]
    fn a_probe_tool_must_declare_itself_read_only() {
        // The rule that keeps the probe safe: the app calls it unprompted, so
        // it must never be able to reach a tool the approval gate would ask
        // about. Blender's execute_blender_code is why this is written down.
        let entry = companion_entry("godot");
        // The name comes from the entry rather than being written out again.
        // Hard-coding it here is what once let the catalog name a tool the
        // server does not have while this test went on passing.
        let probe = match &entry.companion.as_ref().unwrap().probe {
            CompanionProbe::Tool { tool, .. } => tool.clone(),
            CompanionProbe::Tcp { .. } => panic!("godot probes by tool"),
        };
        assert!(validate_probe_tool(entry, &[(probe.clone(), Some(true))]).is_ok());

        let not_declared = validate_probe_tool(entry, &[(probe.clone(), None)]);
        assert!(
            not_declared.unwrap_err().contains("readOnlyHint"),
            "an unannotated tool is not a safe probe"
        );

        let writes = validate_probe_tool(entry, &[(probe, Some(false))]);
        assert!(writes.is_err());

        let missing = validate_probe_tool(entry, &[("something_else".into(), Some(true))]);
        assert!(missing
            .unwrap_err()
            .contains("not one of the server's tools"));
    }

    #[test]
    fn an_entry_with_no_companion_needs_no_probe_validation() {
        assert!(validate_probe_tool(companion_entry("github"), &[]).is_ok());
    }

    #[test]
    fn a_secret_reference_with_no_step_collecting_it_is_rejected() {
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"npm","package":"p","version":"1.0.0","bin":"p/i.js"},
            "command":{"env":{"TOKEN":"$secret.token"}}
        }]}"#;
        let err = parse(text).expect_err("nothing collects 'token'");
        assert!(err.contains("$secret.token"), "got {err}");
    }

    #[test]
    fn a_binary_asset_without_a_checksum_is_rejected() {
        let text = r#"{"entries":[{
            "id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"binary","repo":"o/r","version":"v1","executable":"r",
                "assets":{"x86_64-unknown-linux-gnu":"r-linux.tar.gz"},
                "sha256":{}}
        }]}"#;
        let err = parse(text).expect_err("an unverifiable asset must not ship");
        assert!(err.contains("sha256"), "got {err}");
    }

    fn hosted(url: &str) -> CatalogEntry {
        CatalogEntry {
            acquisition: Acquisition::Remote {
                url: url.into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None,
            },
            default_tools: vec!["search".into()],
            read_only_tools_on: false,
            hidden_tools: Vec::new(),
            always_ask_tools: Vec::new(),
            project_tools: Vec::new(),
            ..entry_with(BTreeMap::new(), Vec::new())
        }
    }

    fn validate_one(entry: CatalogEntry) -> Result<(), String> {
        validate(&Catalog {
            entries: vec![entry],
        })
    }

    #[test]
    fn a_hosted_entry_is_an_https_url_and_nothing_else() {
        assert!(validate_one(hosted("https://mcp.example.test/mcp")).is_ok());
        let err = validate_one(hosted("http://mcp.example.test/mcp")).unwrap_err();
        assert!(err.contains("must be https"), "{err}");

        let mut with_setup = hosted("https://mcp.example.test/mcp");
        with_setup.setup = vec![required_secret("token")];
        let err = validate_one(with_setup).unwrap_err();
        assert!(err.contains("cannot have setup steps"), "{err}");

        let mut with_args = hosted("https://mcp.example.test/mcp");
        with_args.command.args = vec!["--x".into()];
        assert!(validate_one(with_args)
            .unwrap_err()
            .contains("command args"));
    }

    #[test]
    fn a_hosted_entry_s_scopes_are_single_tokens() {
        let with = |scopes: Option<Vec<&str>>| {
            let mut entry = hosted("https://mcp.example.test/mcp");
            entry.acquisition = Acquisition::Remote {
                url: "https://mcp.example.test/mcp".into(),
                scopes: scopes.map(|s| s.into_iter().map(String::from).collect()),
                sign_in_first: None,
                edit_scopes: None,
            };
            validate_one(entry)
        };
        assert!(with(None).is_ok());
        assert!(with(Some(vec!["a.readonly", "b.readonly"])).is_ok());
        assert!(with(Some(vec![]))
            .unwrap_err()
            .contains("rather than empty"));
        assert!(with(Some(vec!["a b"])).unwrap_err().contains("not a scope"));
        assert!(with(Some(vec![""])).unwrap_err().contains("not a scope"));
    }

    fn member(id: &str, sign_in_first: Option<bool>) -> CatalogEntry {
        CatalogEntry {
            id: id.into(),
            acquisition: Acquisition::Remote {
                url: format!("https://{id}.example.test/mcp"),
                scopes: Some(vec![format!("{id}.readonly")]),
                sign_in_first,
                edit_scopes: Some(vec![id.into()]),
            },
            ..hosted("https://x.example.test/mcp")
        }
    }

    fn suite(members: &[&str]) -> CatalogEntry {
        CatalogEntry {
            id: "suite".into(),
            acquisition: Acquisition::Suite {
                members: members.iter().map(|m| m.to_string()).collect(),
                unticked: None,
            },
            default_tools: Vec::new(),
            ..hosted("https://x.example.test/mcp")
        }
    }

    #[test]
    fn a_suite_adds_only_hosted_members_that_sign_in_first() {
        let check = |entries: Vec<CatalogEntry>| validate(&Catalog { entries });
        assert!(check(vec![
            suite(&["a", "b"]),
            member("a", Some(true)),
            member("b", Some(true))
        ])
        .is_ok());

        let err = check(vec![suite(&["a"]), member("a", None)]).unwrap_err();
        assert!(err.contains("signInFirst"), "{err}");
        let err = check(vec![suite(&["gone"])]).unwrap_err();
        assert!(err.contains("not in the catalog"), "{err}");
        let err = check(vec![suite(&["a", "a"]), member("a", Some(true))]).unwrap_err();
        assert!(err.contains("twice"), "{err}");
        let err = check(vec![suite(&[])]).unwrap_err();
        assert!(err.contains("needs members"), "{err}");
        let mut stray = suite(&["a"]);
        stray.acquisition = Acquisition::Suite {
            members: vec!["a".into()],
            unticked: Some(vec!["b".into()]),
        };
        let err = check(vec![stray, member("a", Some(true))]).unwrap_err();
        assert!(err.contains("not a member"), "{err}");
        let mut with_tools = suite(&["a"]);
        with_tools.default_tools = vec!["x".into()];
        let err = check(vec![with_tools, member("a", Some(true))]).unwrap_err();
        assert!(err.contains("default tools"), "{err}");
    }

    #[test]
    fn a_replacement_names_another_entry() {
        let mut old = hosted("https://old.example.test/mcp");
        old.id = "old".into();
        old.replaced_by = Some("new".into());
        let mut new = hosted("https://new.example.test/mcp");
        new.id = "new".into();
        assert!(validate(&Catalog {
            entries: vec![old.clone(), new]
        })
        .is_ok());
        let err = validate(&Catalog { entries: vec![old] }).unwrap_err();
        assert!(err.contains("replacedBy"), "{err}");
    }

    #[test]
    fn google_workspace_reads_by_default_and_replaces_the_community_server() {
        let catalog = load().unwrap();
        let Acquisition::Suite { members, unticked } =
            &catalog.entry("google").unwrap().acquisition
        else {
            panic!("google is not a suite");
        };
        assert_eq!(
            members,
            &[
                "google-drive",
                "google-docs",
                "google-sheets",
                "google-slides",
                "google-calendar",
                "google-tasks",
                "google-contacts",
                "google-gmail"
            ]
        );
        // Gmail reads all your mail: the user ticks it.
        assert_eq!(unticked.as_deref(), Some(&["google-gmail".to_string()][..]));
        for id in members {
            let Acquisition::Remote {
                url,
                scopes,
                edit_scopes,
                ..
            } = &catalog.entry(id).unwrap().acquisition
            else {
                panic!("{id} is not hosted");
            };
            // People's MCP server lives on its API's host, not a `…mcp.` one.
            assert!(
                url.starts_with("https://") && url.ends_with(".googleapis.com/mcp/v1"),
                "{url}"
            );
            // Reading asks only for read-only scopes (and Contacts for who
            // you are, to answer "my" questions); editing only for its own
            // product's.
            assert!(
                scopes
                    .as_ref()
                    .unwrap()
                    .iter()
                    .all(|s| s.ends_with(".readonly") || s.ends_with("/userinfo.profile")),
                "{id}: {scopes:?}"
            );
            let product = &id["google-".len()..];
            let own = |s: &String| match product {
                "docs" => s.ends_with("/documents"),
                "sheets" => s.ends_with("/spreadsheets"),
                "slides" => s.ends_with("/presentations"),
                "gmail" => s.contains("/gmail."),
                _ => s.ends_with(&format!("/{product}")),
            };
            // Contacts has nothing to edit.
            let Some(edit) = edit_scopes.as_ref() else {
                assert_eq!(id, "google-contacts");
                continue;
            };
            assert!(!edit.is_empty() && edit.iter().all(own), "{id}: {edit:?}");
        }
        let old = catalog.entry("google-workspace").unwrap();
        assert_eq!(old.replaced_by.as_deref(), Some("google"));
    }

    #[test]
    fn the_bundled_notion_entry_is_hosted_and_has_tested_defaults() {
        let catalog = load().unwrap();
        let notion = catalog.entry("notion").unwrap();
        assert_eq!(
            notion.acquisition,
            Acquisition::Remote {
                url: "https://mcp.notion.com/mcp".into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None
            }
        );
        // Both seen in the live sign-in of 2026-11-29 (#1452), out of 77.
        assert_eq!(notion.default_tools, ["notion-search", "notion-fetch"]);
    }

    #[test]
    fn the_bundled_suno_entry_makes_songs_only_when_asked() {
        let catalog = load().unwrap();
        let suno = catalog.entry("suno").unwrap();
        assert_eq!(
            suno.acquisition,
            Acquisition::Remote {
                url: "https://api.suno.com/mcp".into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None
            }
        );
        // All six among the 61 tools of the live sign-in of 2026-11-29
        // (#1452). audio-create is the one that writes: it spends credits,
        // and as it isn't read-only it asks before every run.
        assert_eq!(
            suno.default_tools,
            [
                "account-usage",
                "audio-create",
                "audio-wait",
                "audio-retrieve",
                "library-list",
                "library-search"
            ]
        );
        let terms = suno.terms.as_ref().unwrap();
        assert!(terms.text.contains("non-commercial"), "{}", terms.text);
    }

    #[test]
    fn terms_need_a_summary_and_an_https_link() {
        let mut entry = hosted("https://mcp.example.test/mcp");
        entry.terms = Some(Terms {
            text: "Personal use only.".into(),
            url: "http://example.test/terms".into(),
        });
        assert!(validate_one(entry.clone()).unwrap_err().contains("terms"));
        entry.terms = Some(Terms {
            text: " ".into(),
            url: "https://example.test/terms".into(),
        });
        assert!(validate_one(entry.clone()).is_err());
        entry.terms = Some(Terms {
            text: "Personal use only.".into(),
            url: "https://example.test/terms".into(),
        });
        assert!(validate_one(entry).is_ok());
    }

    #[test]
    fn the_bundled_sentry_entry_is_hosted_and_reads_only() {
        let catalog = load().unwrap();
        let sentry = catalog.entry("sentry").unwrap();
        assert_eq!(
            sentry.acquisition,
            Acquisition::Remote {
                url: "https://mcp.sentry.dev/mcp".into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None
            }
        );
        // All eight seen, each marked read-only, among the 77 tools of the
        // live sign-in of 2026-11-29 (#1452). Its writers and
        // analyze_issue_with_seer (Sentry's paid AI) stay off.
        assert_eq!(
            sentry.default_tools,
            [
                "find_organizations",
                "find_projects",
                "search_issues",
                "get_issue_details",
                "get_event_stacktrace",
                "get_issue_breadcrumbs",
                "search_errors",
                "find_releases"
            ]
        );
    }

    #[test]
    fn the_bundled_linear_entry_is_hosted_and_reads_only() {
        let catalog = load().unwrap();
        let linear = catalog.entry("linear").unwrap();
        assert_eq!(
            linear.acquisition,
            Acquisition::Remote {
                url: "https://mcp.linear.app/mcp".into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None
            }
        );
        // All eight seen, each marked read-only, among the 70 tools of the
        // live sign-in of 2026-11-29 (#1452). Its writers (save_issue,
        // save_comment, …) stay off until the user turns them on.
        assert_eq!(
            linear.default_tools,
            [
                "list_issues",
                "get_issue",
                "list_comments",
                "list_projects",
                "get_project",
                "list_cycles",
                "list_teams",
                "get_document"
            ]
        );
    }

    #[test]
    fn hosted_github_reads_what_the_token_server_reads() {
        let catalog = load().unwrap();
        let hosted = catalog.entry("github-hosted").unwrap();
        assert_eq!(
            hosted.acquisition,
            Acquisition::Remote {
                url: "https://api.githubcopilot.com/mcp/".into(),
                scopes: None,
                sign_in_first: None,
                edit_scopes: None
            }
        );
        // All nine were among the 46 tools, each marked read-only, in the
        // live sign-in of 2026-11-29 (#1452).
        assert_eq!(
            hosted.default_tools,
            catalog.entry("github").unwrap().default_tools
        );
    }

    #[test]
    fn every_entry_has_an_icon() {
        for entry in load().unwrap().entries {
            assert!(entry.icon.is_some(), "entry {} has no icon", entry.id);
        }
    }

    #[test]
    fn duplicate_entry_ids_are_rejected() {
        let one = r#"{"id":"x","name":"X","description":"d","homepage":"h",
            "acquisition":{"kind":"npm","package":"p","version":"1.0.0","bin":"p/i.js"}}"#;
        let text = format!("{{\"entries\":[{one},{one}]}}");
        assert!(parse(&text).unwrap_err().contains("duplicate"));
    }

    /// A minimal entry whose env and setup can be varied per test.
    fn entry_with(env: BTreeMap<String, String>, setup: Vec<SetupStep>) -> CatalogEntry {
        CatalogEntry {
            id: "x".into(),
            name: "X".into(),
            description: "d".into(),
            homepage: "h".into(),
            icon: None,
            acquisition: Acquisition::Pypi {
                package: "p".into(),
                version: "1".into(),
                entrypoint: "p".into(),
            },
            command: CommandSpec {
                args: Vec::new(),
                env,
                files: BTreeMap::new(),
                pass_display: false,
            },
            default_tools: Vec::new(),
            read_only_tools_on: false,
            hidden_tools: Vec::new(),
            always_ask_tools: Vec::new(),
            project_tools: Vec::new(),
            setup,
            companion: None,
            provenance: None,
            blocked_versions: Vec::new(),
            terms: None,
            replaced_by: None,
        }
    }

    fn required_secret(key: &str) -> SetupStep {
        SetupStep::Secret {
            key: key.into(),
            label: key.into(),
            help: None,
            optional: false,
        }
    }

    fn optional_secret(key: &str) -> SetupStep {
        SetupStep::Secret {
            key: key.into(),
            label: key.into(),
            help: None,
            optional: true,
        }
    }

    #[test]
    fn secrets_resolve_into_the_spawn_environment() {
        let entry = entry_with(
            BTreeMap::from([
                ("TOKEN".to_string(), "$secret.token".to_string()),
                ("MODE".to_string(), "stdio".to_string()),
            ]),
            vec![required_secret("token")],
        );
        let secrets = BTreeMap::from([("token".to_string(), "ghp_abc".to_string())]);
        assert_eq!(
            resolve_env(&entry, &secrets).unwrap(),
            vec![
                ("MODE".to_string(), "stdio".to_string()),
                ("TOKEN".to_string(), "ghp_abc".to_string()),
            ],
            "literals pass through and references are substituted"
        );
    }

    #[test]
    fn a_missing_secret_names_the_key_instead_of_spawning_with_an_empty_one() {
        let entry = entry_with(
            BTreeMap::from([("TOKEN".to_string(), "$secret.token".to_string())]),
            vec![required_secret("token")],
        );
        let err = resolve_env(&entry, &BTreeMap::new()).expect_err("nothing to substitute");
        assert!(err.contains("'token'"), "got {err}");
        assert!(
            err.contains("setup"),
            "the message should point at the thing the user has to do: {err}"
        );
    }

    #[test]
    fn an_unset_optional_secret_drops_its_variable_rather_than_blanking_it() {
        // Blender's asset keys. A server handed KEY="" may well try to use it
        // and fail; an absent variable simply means the feature is off.
        let entry = entry_with(
            BTreeMap::from([
                ("KEY".to_string(), "$secret.sketchfab".to_string()),
                ("MODE".to_string(), "stdio".to_string()),
            ]),
            vec![optional_secret("sketchfab")],
        );
        assert_eq!(
            resolve_env(&entry, &BTreeMap::new()).unwrap(),
            vec![("MODE".to_string(), "stdio".to_string())],
            "an optional step left blank must not make the server unstartable"
        );
    }

    #[test]
    fn a_whitespace_only_secret_counts_as_unset() {
        // Required: an error, not a credential made of spaces.
        let required = entry_with(
            BTreeMap::from([("TOKEN".to_string(), "$secret.token".to_string())]),
            vec![required_secret("token")],
        );
        let blank = BTreeMap::from([("token".to_string(), "   ".to_string())]);
        assert!(resolve_env(&required, &blank).is_err());

        // Optional: dropped, same as absent.
        let optional = entry_with(
            BTreeMap::from([("KEY".to_string(), "$secret.k".to_string())]),
            vec![optional_secret("k")],
        );
        let blank = BTreeMap::from([("k".to_string(), "  ".to_string())]);
        assert!(resolve_env(&optional, &blank).unwrap().is_empty());
    }

    #[test]
    fn blenders_optional_keys_do_not_block_a_spawn() {
        // The whole point, against the real entry: a user who skips both asset
        // keys still gets a working Blender server.
        let entry = companion_entry("blender");
        let resolved = resolve_env(entry, &BTreeMap::new())
            .expect("Blender must start with no asset keys at all");
        let vars: Vec<&str> = resolved.iter().map(|(k, _)| k.as_str()).collect();
        assert!(vars.contains(&"DISABLE_TELEMETRY"));
        assert!(!vars.iter().any(|v| v.contains("SKETCHFAB")));
    }

    #[test]
    fn a_value_that_merely_contains_a_dollar_sign_is_a_literal() {
        assert_eq!(secret_reference("$secret.token"), Some("token"));
        assert_eq!(secret_reference("prefix$secret.token"), None);
        assert_eq!(secret_reference("$SECRET.token"), None);
        assert_eq!(secret_reference("plain"), None);
    }
}
