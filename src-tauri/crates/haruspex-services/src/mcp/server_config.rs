//! One configured MCP server, as stored in settings.
//!
//! Mirrors `EmailAccount`'s conventions deliberately: a frontend-generated UUID
//! as the stable key, a human label, a per-server `enabled` toggle, and
//! camelCase serde so one object round-trips through `invoke` untranslated.
//! Anything that reads as "how is this different from an email account" should
//! have an answer, and mostly does not.
//!
//! # Secrets
//!
//! Secrets collected during guided setup, and a remote server's bearer token,
//! live in the secret store (`secrets.rs`) under [`secret_store_key`], as email
//! passwords do. The config keeps an empty value in `secrets` and lists the key
//! in `stored_secrets`; [`McpServerConfig::resolved`] reads them back inside
//! Rust when a server is started, runs a setup command or connects, so they
//! never cross to the webview. The frontend writes, migrates and deletes them
//! (`stores/mcpSecrets.ts`).
//!
//! A custom server's secret environment variables are kept the same way,
//! under [`CUSTOM_ENV_PREFIX`] keys. Its `args`, and a remote server's `url`,
//! stay in the settings blob. Either can carry a credential; the settings
//! fields say not to, and `Debug` below hides both.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a configured server came to exist.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum McpServerSource {
    /// Installed from the bundled catalog. `entryId` is the catalog entry's id,
    /// which is what lets a later app version notice a version bump.
    #[serde(rename_all = "camelCase")]
    Catalog { entry_id: String },
    /// Tier 3: the user supplied a command directly. No catalog entry, no
    /// guided setup, and the same approval rules — a hand-configured server is
    /// not more trusted than a curated one.
    #[serde(rename_all = "camelCase")]
    Custom {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// A server reached over the network rather than spawned. Nothing is
    /// installed, so there is no server directory and no runtime involved; the
    /// credential, when there is one, lives in `secrets` under
    /// [`REMOTE_TOKEN_KEY`] like every other MCP secret.
    #[serde(rename_all = "camelCase")]
    Remote {
        url: String,
        /// The catalog entry it was added from, when it was: its icon and
        /// tested `defaultTools` come from there. Absent for one the user
        /// added by URL.
        #[serde(default)]
        #[ts(optional)]
        entry_id: Option<String>,
        /// App Toolchest only: the certificate of the authority its own is
        /// signed by, which a person accepted ([`McpServerConfig::own_ca`]).
        /// None when its certificate is one everybody trusts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        ca_pem: Option<String>,
        /// App Toolchest only: the id the server gives itself, which it
        /// keeps when its address changes. None from an older one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        toolchest_id: Option<String>,
    },
}

/// A custom command's arguments and a remote URL's path and query can carry
/// a credential (`--api-key=…`, `?token=…`): printed as a count and as scheme
/// and host, like the secrets `McpServerConfig`'s `Debug` already hides.
impl std::fmt::Debug for McpServerSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Catalog { entry_id } => f
                .debug_struct("Catalog")
                .field("entry_id", entry_id)
                .finish(),
            Self::Custom { program, args } => f
                .debug_struct("Custom")
                .field("program", program)
                .field("args", &format_args!("<{} args>", args.len()))
                .finish(),
            Self::Remote {
                url,
                entry_id,
                ca_pem,
                toolchest_id,
            } => f
                .debug_struct("Remote")
                .field("url", &crate::text_util::url_for_log(url))
                .field("entry_id", entry_id)
                .field("own_ca", &ca_pem.is_some())
                .field("toolchest_id", toolchest_id)
                .finish(),
        }
    }
}

/// The catalog entry a connected App Toolchest keeps.
pub const APP_TOOLCHEST_ENTRY: &str = "app-toolchest";

/// Where a remote server's bearer token lives in `secrets`.
///
/// A named constant rather than a literal in three places: the settings UI
/// writes it, the spawn path reads it, and a typo between them would produce a
/// server that authenticates as nobody with no error to explain it.
pub const REMOTE_TOKEN_KEY: &str = "remoteToken";

/// The `secrets` key prefix for a custom server's environment variables:
/// `env:API_KEY` is passed to the server as `API_KEY`.
pub const CUSTOM_ENV_PREFIX: &str = "env:";

/// `[A-Za-z_][A-Za-z0-9_]*`, the names every platform's shell accepts.
fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn default_true() -> bool {
    true
}

/// Which agent surfaces expose this server's tools by default.
///
/// Direct non-agent integrations (Home GitHub cards, Code PR badge) ignore
/// these switches and follow the master `enabled` toggle alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct McpServerAccess {
    /// Interactive Chat turns (still excluded in Lean mode).
    #[serde(default = "default_true")]
    pub chat: bool,
    /// Default for new Code sessions; individual sessions can override this.
    #[serde(default = "default_true")]
    pub code: bool,
    /// Shell tabs switched to Full access. Read-only Shell never exposes MCP.
    #[serde(default)]
    pub shell: bool,
}

impl Default for McpServerAccess {
    fn default() -> Self {
        Self {
            chat: true,
            code: true,
            shell: false,
        }
    }
}

/// A server the user has added.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    /// Stable UUID, generated by the frontend when the user adds the server.
    /// Used as the lookup key so relabelling does not break a running session
    /// or an in-flight tool reference.
    pub id: String,

    /// Human-facing label. Defaults to the catalog entry's name, but the user
    /// can have two GitHub servers for two accounts.
    pub label: String,

    /// Master per-server toggle. When false the server is not started and its
    /// tools do not reach the agent.
    pub enabled: bool,

    pub source: McpServerSource,

    /// Secrets collected during guided setup, keyed by the step's `key`. A
    /// catalog entry's `env` refers to these as `$secret.<key>`.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,

    /// The `secrets` keys whose values are kept in the secret store, under
    /// `mcp:<id>:<key>`, with an empty value in `secrets`. Rust reads them only
    /// when it launches the server, runs a setup command or connects.
    #[serde(default)]
    #[ts(optional)]
    pub stored_secrets: Option<Vec<String>>,

    /// Per-tool enablement, keyed by the tool's own name. A tool absent from
    /// this map has never been decided on and falls back to the catalog
    /// entry's tested `defaultTools`; Phase 05 owns that resolution.
    #[serde(default)]
    pub tool_enabled: BTreeMap<String, bool>,

    /// Whether this server's traffic goes through the app's proxy.
    ///
    /// Defaults to following the app setting, which already never proxies
    /// loopback. The override is an escape hatch for the cases an address
    /// cannot decide: a public host the user wants reached direct, or an
    /// internal one that does need the proxy despite the bypass rules.
    ///
    /// Only meaningful for a remote server. A stdio server communicates over a
    /// pipe — there is no connection to proxy — so this is ignored for one, and
    /// the UI does not offer it.
    #[serde(default)]
    pub proxy_use: crate::proxy::ProxyUse,

    /// Whether the guided setup ran to completion. A server whose setup was
    /// abandoned halfway is configured but not startable, and the UI has to be
    /// able to say which.
    #[serde(default)]
    pub setup_complete: bool,

    /// Directories an `addon` setup step has been installed into.
    ///
    /// Lives here rather than in the wizard's own progress because a companion
    /// addon is per project: a user who adds a second Godot project needs the
    /// addon there too, long after setup finished. The settings row reads this
    /// to show where it went and to offer another project.
    #[serde(default)]
    pub addon_projects: Vec<String>,

    /// Per-surface exposure defaults (Chat, Code default, Shell Full access).
    #[serde(default)]
    pub access: McpServerAccess,

    /// On a server with users: everyone's turns may use it, with the
    /// credentials an admin set it up with. Otherwise only admins' do
    /// (`haruspex_core::tools::mcp::access::server_usable`). Means nothing
    /// on the desktop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub shared: bool,

    /// The server user who added it for themselves
    /// (`haruspex_core::tools::mcp::access::OWN_SERVERS_KEY`), set by Rust
    /// when it reads one from their file: its secrets are theirs
    /// ([`McpServerConfig::secret_key`]), and it may reach only public
    /// addresses. None for the instance's servers. Never stored or sent.
    #[serde(skip)]
    #[ts(skip)]
    pub owner: Option<String>,

    /// The sign-in this remote server shares with others added from the
    /// same suite card (`catalog::Acquisition::Suite`): its OAuth client and
    /// tokens are kept under this key instead of the server's own id, so
    /// signing in to one signs in to them all (`oauth::Whose::of`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sign_in_group: Option<String>,

    /// What its sign-in asks for, chosen when it was added: a suite's
    /// members ask for every member's scopes at the access picked. Absent,
    /// the catalog entry's reading scopes apply (`oauth::catalog_scopes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub oauth_scopes: Option<Vec<String>>,
}

/// By hand, so a `{:?}` in a log or an error shows which secrets are set but
/// never their values.
impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            id,
            label,
            enabled,
            source,
            secrets,
            stored_secrets,
            tool_enabled,
            proxy_use,
            setup_complete,
            addon_projects,
            access,
            shared,
            owner,
            sign_in_group,
            oauth_scopes,
        } = self;
        let secrets: BTreeMap<&str, &str> = secrets
            .iter()
            .map(|(k, v)| (k.as_str(), crate::text_util::redacted(v)))
            .collect();
        f.debug_struct("McpServerConfig")
            .field("id", id)
            .field("label", label)
            .field("enabled", enabled)
            .field("source", source)
            .field("secrets", &secrets)
            .field("stored_secrets", stored_secrets)
            .field("tool_enabled", tool_enabled)
            .field("proxy_use", proxy_use)
            .field("setup_complete", setup_complete)
            .field("addon_projects", addon_projects)
            .field("access", access)
            .field("shared", shared)
            .field("owner", owner)
            .field("sign_in_group", sign_in_group)
            .field("oauth_scopes", oauth_scopes)
            .finish()
    }
}

/// Where a server's setup secret is kept in the secret store.
pub fn secret_store_key(server_id: &str, key: &str) -> String {
    format!("mcp:{server_id}:{key}")
}

/// [`secret_store_key`] for a server `owner` added for themselves, under
/// their prefix (`secrets::owned_key`), so a server of the same id that
/// someone else has, or had, never shares their token.
pub fn own_secret_key(owner: Option<&str>, server_id: &str, key: &str) -> Result<String, String> {
    let key = secret_store_key(server_id, key);
    match owner {
        Some(user) => haruspex_core::secrets::user_key(user, &key),
        None => Ok(key),
    }
}

impl McpServerConfig {
    /// This config with every stored secret read back into `secrets`. Called
    /// at the point of use, inside Rust, so the values never cross to the
    /// webview.
    pub async fn resolved(&self) -> Result<McpServerConfig, String> {
        let mut out = self.clone();
        // A sign-in's tokens and client are read and rewritten in `oauth.rs`
        // (the tokens at every refresh), so a copy here would only go stale.
        for key in self
            .stored_secrets
            .iter()
            .flatten()
            .filter(|k| *k != super::oauth::OAUTH_KEY && *k != super::oauth::CLIENT_KEY)
        {
            let value = crate::secrets::require(
                &self.secret_key(key)?,
                &format!("'{key}' value for {}", self.label),
            )
            .await?;
            out.secrets.insert(key.clone(), value);
        }
        Ok(out)
    }

    /// Whether this server should be started: enabled, and finished being set
    /// up. Custom and remote servers have no setup steps, so they are complete
    /// by construction — but the flag is still what decides, so every path
    /// shares one rule.
    pub fn is_startable(&self) -> bool {
        self.enabled && self.setup_complete
    }

    /// The URL for a remote server, if this is one.
    pub fn remote_url(&self) -> Option<&str> {
        match &self.source {
            McpServerSource::Remote { url, .. } => Some(url),
            _ => None,
        }
    }

    /// Whether this is the App Toolchest connection (`app_toolchest`).
    pub fn is_app_toolchest(&self) -> bool {
        matches!(&self.source, McpServerSource::Remote { entry_id: Some(id), .. }
            if id == APP_TOOLCHEST_ENTRY)
    }

    /// The authority accepted for this server, trusted for it alone. Only the
    /// App Toolchest connection has one: on any other server it is ignored
    /// here, and refused when saved ([`Self::check_own_ca`]).
    pub fn own_ca(&self) -> Option<&str> {
        match &self.source {
            McpServerSource::Remote { ca_pem, .. } if self.is_app_toolchest() => ca_pem.as_deref(),
            _ => None,
        }
    }

    /// The id the connected App Toolchest gave itself.
    pub fn toolchest_id(&self) -> Option<&str> {
        match &self.source {
            McpServerSource::Remote { toolchest_id, .. } => toolchest_id.as_deref(),
            _ => None,
        }
    }

    /// Whether this may be saved as far as its own authority goes.
    pub fn check_own_ca(&self) -> Result<(), String> {
        let McpServerSource::Remote {
            url,
            ca_pem: Some(pem),
            ..
        } = &self.source
        else {
            return Ok(());
        };
        if !self.is_app_toolchest() {
            return Err(format!(
                "'{}': only App Toolchest can have a certificate of its own",
                self.label
            ));
        }
        if !url.trim().starts_with("https://") {
            return Err(format!(
                "'{}': a certificate needs an https address",
                self.label
            ));
        }
        super::own_ca::OwnCa::parse(pem).map(|_| ())
    }

    /// A custom server's secret environment variables: every `secrets` entry
    /// keyed [`CUSTOM_ENV_PREFIX`]`NAME`, as `(NAME, value)`. Empty values are
    /// skipped, so call it on a [`Self::resolved`] config. A name that is not
    /// a plain variable name is skipped too, since the frontend checks it and
    /// anything else came from a hand-edited settings file.
    pub fn custom_env(&self) -> Vec<(String, String)> {
        self.secrets
            .iter()
            .filter_map(|(key, value)| {
                let name = key.strip_prefix(CUSTOM_ENV_PREFIX)?;
                (is_env_name(name) && !value.is_empty()).then(|| (name.to_string(), value.clone()))
            })
            .collect()
    }

    /// The pasted credential for a remote server. Empty until [`Self::resolved`]
    /// when it is kept in the secret store.
    pub fn remote_token(&self) -> Option<&str> {
        self.secrets.get(REMOTE_TOKEN_KEY).map(String::as_str)
    }

    /// Whether the user signed in to this server in the browser. The tokens
    /// themselves never reach the config; the frontend lists their key once
    /// the sign-in finished.
    /// Where this server's secret `key` is kept: `mcp:<id>:<key>`, under
    /// its [`owner`](Self::owner)'s prefix for one of their own.
    pub fn secret_key(&self, key: &str) -> Result<String, String> {
        own_secret_key(self.owner.as_deref(), &self.id, key)
    }

    pub fn signed_in(&self) -> bool {
        self.stored_secrets
            .iter()
            .flatten()
            .any(|k| k == super::oauth::OAUTH_KEY)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn debug_hides_custom_args_and_a_remote_url_s_path() {
        let custom = McpServerSource::Custom {
            program: "npx".into(),
            args: vec!["server".into(), "--api-key=sk-SECRET".into()],
        };
        let remote = McpServerSource::Remote {
            url: "https://mcp.example.com/v1?token=sk-SECRET".into(),
            entry_id: None,
            ca_pem: None,
            toolchest_id: None,
        };
        let shown = format!("{custom:?} {remote:?}");
        assert!(!shown.contains("sk-SECRET"), "{shown}");
        assert!(
            shown.contains("npx") && shown.contains("<2 args>"),
            "{shown}"
        );
        assert!(shown.contains("https://mcp.example.com"), "{shown}");
    }
    use super::*;

    fn catalog_server() -> McpServerConfig {
        McpServerConfig {
            id: "11111111-1111-1111-1111-111111111111".into(),
            label: "GitHub".into(),
            enabled: true,
            source: McpServerSource::Catalog {
                entry_id: "github".into(),
            },
            secrets: BTreeMap::from([("token".into(), "ghp_x".into())]),
            stored_secrets: None,
            tool_enabled: BTreeMap::new(),
            proxy_use: crate::proxy::ProxyUse::Auto,
            setup_complete: true,
            addon_projects: Vec::new(),
            access: McpServerAccess::default(),
            shared: false,
            owner: None,
            sign_in_group: None,
            oauth_scopes: None,
        }
    }

    #[tokio::test]
    async fn stored_secrets_are_read_back_at_the_point_of_use() {
        crate::secrets::seed_for_test(
            "mcp:11111111-1111-1111-1111-111111111111:token",
            "ghp_stored",
        );
        let mut config = catalog_server();
        config.secrets = BTreeMap::from([("token".into(), String::new())]);
        config.stored_secrets = Some(vec!["token".into()]);
        let resolved = config.resolved().await.unwrap();
        assert_eq!(resolved.secrets["token"], "ghp_stored");
        // The config the webview holds is untouched.
        assert_eq!(config.secrets["token"], "");
    }

    #[tokio::test]
    async fn a_remote_server_connects_with_its_stored_token() {
        let id = "22222222-2222-2222-2222-222222222222";
        crate::secrets::seed_for_test(&secret_store_key(id, REMOTE_TOKEN_KEY), "sk_stored");
        let remote = McpServerConfig {
            id: id.into(),
            source: McpServerSource::Remote {
                url: "https://mcp.example.test/mcp".into(),
                entry_id: None,
                ca_pem: None,
                toolchest_id: None,
            },
            secrets: BTreeMap::from([(REMOTE_TOKEN_KEY.to_string(), String::new())]),
            stored_secrets: Some(vec![REMOTE_TOKEN_KEY.into()]),
            ..catalog_server()
        };
        let resolved = remote.resolved().await.unwrap();
        assert_eq!(resolved.remote_token(), Some("sk_stored"));
    }

    #[test]
    fn custom_env_takes_only_plain_names_with_values() {
        let config = McpServerConfig {
            secrets: BTreeMap::from([
                ("env:API_KEY".into(), "sk".into()),
                ("env:EMPTY".into(), String::new()),
                ("env:1BAD".into(), "x".into()),
                ("env:A=B".into(), "x".into()),
                ("token".into(), "ghp".into()),
            ]),
            ..catalog_server()
        };
        assert_eq!(
            config.custom_env(),
            vec![("API_KEY".to_string(), "sk".to_string())]
        );
    }

    #[test]
    fn debug_names_secrets_but_never_prints_them() {
        let shown = format!("{:?}", catalog_server());
        assert!(!shown.contains("ghp_x"), "{shown}");
        assert!(shown.contains("\"token\": \"<redacted>\""), "{shown}");
    }

    #[test]
    fn a_server_is_only_startable_once_setup_finished() {
        let mut server = catalog_server();
        assert!(server.is_startable());

        server.setup_complete = false;
        assert!(
            !server.is_startable(),
            "a half-configured server would fail at spawn with a missing credential"
        );

        server.setup_complete = true;
        server.enabled = false;
        assert!(!server.is_startable());
    }

    #[test]
    fn an_older_settings_blob_without_the_new_maps_still_loads() {
        // Every map and flag added since the first release has a serde default,
        // so a user upgrading does not lose their servers to a parse failure.
        let stored = serde_json::json!({
            "id": "abc",
            "label": "GitHub",
            "enabled": true,
            "source": { "kind": "catalog", "entryId": "github" }
        });
        let parsed: McpServerConfig = serde_json::from_value(stored).unwrap();
        assert!(parsed.secrets.is_empty());
        assert!(parsed.tool_enabled.is_empty());
        assert!(
            !parsed.setup_complete,
            "an unknown setup state must read as incomplete, not as ready to run"
        );
    }

    #[test]
    fn a_server_follows_the_app_proxy_setting_by_default() {
        // The default has to be the one that needs no thought: the app setting
        // already declines to proxy loopback, so most servers never need the
        // override at all.
        assert_eq!(catalog_server().proxy_use, crate::proxy::ProxyUse::Auto);
    }

    #[test]
    fn an_older_settings_blob_predating_the_override_reads_as_auto() {
        let stored = serde_json::json!({
            "id": "abc",
            "label": "GitHub",
            "enabled": true,
            "source": { "kind": "catalog", "entryId": "github" }
        });
        let parsed: McpServerConfig = serde_json::from_value(stored).unwrap();
        assert_eq!(parsed.proxy_use, crate::proxy::ProxyUse::Auto);
    }

    #[test]
    fn a_remote_server_carries_its_url_and_token() {
        let remote = McpServerConfig {
            source: McpServerSource::Remote {
                url: "https://mcp.example.test/mcp".into(),
                entry_id: None,
                ca_pem: None,
                toolchest_id: None,
            },
            secrets: BTreeMap::from([(REMOTE_TOKEN_KEY.to_string(), "abc".to_string())]),
            ..catalog_server()
        };
        assert_eq!(remote.remote_url(), Some("https://mcp.example.test/mcp"));
        assert_eq!(remote.remote_token(), Some("abc"));
    }

    #[test]
    fn a_local_server_has_no_remote_url() {
        // The caller branches on this, so a stdio server answering with a URL
        // would send it down the HTTP path with nothing to connect to.
        assert_eq!(catalog_server().remote_url(), None);
    }

    #[test]
    fn the_source_tag_round_trips_through_the_ipc_shape() {
        let server = catalog_server();
        let json = serde_json::to_value(&server).unwrap();
        assert_eq!(json["source"]["kind"], "catalog");
        assert_eq!(json["source"]["entryId"], "github");
        assert_eq!(
            serde_json::from_value::<McpServerConfig>(json).unwrap(),
            server
        );
    }

    #[test]
    fn a_remote_server_from_before_the_catalog_had_any_still_loads() {
        let source: McpServerSource =
            serde_json::from_str(r#"{"kind":"remote","url":"https://mcp.example.test/mcp"}"#)
                .unwrap();
        assert_eq!(
            source,
            McpServerSource::Remote {
                url: "https://mcp.example.test/mcp".into(),
                entry_id: None,
                ca_pem: None,
                toolchest_id: None,
            }
        );
        let from_catalog = McpServerSource::Remote {
            url: "https://mcp.notion.com/mcp".into(),
            entry_id: Some("notion".into()),
            ca_pem: None,
            toolchest_id: None,
        };
        let json = serde_json::to_value(&from_catalog).unwrap();
        assert_eq!(json["entryId"], "notion");
    }

    #[test]
    fn access_defaults_for_legacy_and_partial_configs() {
        let legacy = serde_json::json!({
            "id": "abc",
            "label": "GitHub",
            "enabled": true,
            "source": { "kind": "catalog", "entryId": "github" }
        });
        let parsed: McpServerConfig = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            parsed.access,
            McpServerAccess {
                chat: true,
                code: true,
                shell: false,
            }
        );

        let partial = serde_json::json!({
            "id": "abc",
            "label": "GitHub",
            "enabled": true,
            "source": { "kind": "catalog", "entryId": "github" },
            "access": { "shell": true }
        });
        let parsed_partial: McpServerConfig = serde_json::from_value(partial).unwrap();
        assert_eq!(
            parsed_partial.access,
            McpServerAccess {
                chat: true,
                code: true,
                shell: true,
            }
        );
    }
}
