//! App Toolchest, the user's own server that runs the web apps they build.
//!
//! Haruspex connects to at most one. The connection is an ordinary remote MCP
//! server that keeps the catalog entry's id ([`ENTRY_ID`]), so its sign-in,
//! its tokens' renewal and its start are the ones every remote server has.
//! This module adds what only this server needs: finding it at an address
//! ([`detect`]), calling its tools directly ([`client`]), and saying what
//! state the connection is in ([`status`]).
//!
//! A project deploys to one of its apps: [`provision`] makes the app and gives
//! the project git access to it ([`credentials`]), and [`targets`] remembers
//! which it is. [`rules`] says what an agent may do to that app without a
//! question, and [`publish`] shows how it stands and puts it live. [`upload`]
//! commits and pushes for those who can't, or would rather click.
//!
//! On a server with users, only an admin connects it, and it is never shared:
//! its sign-in can create and publish apps. Haruspex uses it for the others,
//! each held to the apps that are theirs ([`access`]), and runs git in the
//! sandbox for them ([`sandboxed_git`]). An admin sees whose each app is and
//! can give it to someone else ([`apps`]); [`takeover`] then ends what the one
//! before still had.

pub mod access;
#[cfg(test)]
pub(crate) mod access_tests;
#[cfg(test)]
mod agent_tests;
pub mod apps;
pub mod client;
pub mod credentials;
#[cfg(test)]
mod deploy_tests;
pub mod detect;
pub mod existing;
#[cfg(test)]
mod existing_tests;
#[cfg(test)]
mod mock;
pub mod provision;
pub mod publish;
#[cfg(test)]
mod publish_tests;
mod push;
pub mod rules;
#[cfg(test)]
mod rules_tests;
mod sandboxed_git;
pub mod takeover;
#[cfg(test)]
mod takeover_tests;
pub mod targets;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tls_tests;
pub mod types;
pub mod upload;
#[cfg(test)]
mod upload_tests;
mod work;

use crate::db::InstanceDb;
use crate::mcp::server_config::McpServerConfig;
use crate::mcp::McpSupervisor;
use client::{AppToolchest, ClientError};

pub use crate::mcp::server_config::APP_TOOLCHEST_ENTRY as ENTRY_ID;

/// How a connection stands. Not connected at all is the caller's to know: it
/// is the absence of a server to ask about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AppToolchestState {
    /// It doesn't answer, or isn't connected.
    Offline,
    /// It answers, and needs the user to sign in.
    SignIn,
    /// It has no background jobs (`job_status`), which creating an app needs.
    TooOld,
    /// The sign-in may not create new apps.
    CannotCreate,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppToolchestStatus {
    pub state: AppToolchestState,
    /// Why, when there is more to say than the state.
    pub detail: Option<String>,
}

/// Whether `config` is the App Toolchest connection.
pub fn is_connection(config: &McpServerConfig) -> bool {
    config.is_app_toolchest()
}

/// The connected App Toolchest in Settings, if there is one.
pub fn saved_connection(db: &InstanceDb) -> Option<McpServerConfig> {
    crate::mcp::autostart::saved(db)
        .servers
        .into_iter()
        .find(is_connection)
}

/// How the connection `id` stands, asked of the server itself.
pub async fn status(supervisor: &McpSupervisor, id: &str) -> AppToolchestStatus {
    let (state, detail) = match check(supervisor, id).await {
        Ok(state) => (state, None),
        Err(ClientError::SignIn) => (AppToolchestState::SignIn, None),
        Err(e) => (AppToolchestState::Offline, Some(e.to_string())),
    };
    AppToolchestStatus { state, detail }
}

async fn check(supervisor: &McpSupervisor, id: &str) -> Result<AppToolchestState, ClientError> {
    let server = AppToolchest::new(supervisor, id);
    if !server.has_tool("job_status").await? {
        return Ok(AppToolchestState::TooOld);
    }
    Ok(match server.apps_list().await?.can_create_apps {
        true => AppToolchestState::Ready,
        false => AppToolchestState::CannotCreate,
    })
}

/// [`status`] for a browser, which names the server: it must be the one
/// Settings holds.
pub async fn status_of_saved(
    db: &InstanceDb,
    supervisor: &McpSupervisor,
    id: &str,
) -> Result<AppToolchestStatus, String> {
    if saved_connection(db).is_none_or(|c| c.id != id) {
        return Err(format!("'{id}' is not the App Toolchest connection"));
    }
    Ok(status(supervisor, id).await)
}

#[cfg(test)]
mod tests {
    use super::mock::{connected, Mock};
    use super::*;

    async fn state_of(mock: Mock) -> AppToolchestStatus {
        let (sup, _) = connected(mock).await;
        status(&sup, "at").await
    }

    #[tokio::test]
    async fn each_state_is_told_apart() {
        let plain = |state| AppToolchestStatus {
            state,
            detail: None,
        };
        assert_eq!(
            state_of(Mock::default()).await,
            plain(AppToolchestState::Ready)
        );
        assert_eq!(
            state_of(Mock {
                can_create: false,
                ..Mock::default()
            })
            .await,
            plain(AppToolchestState::CannotCreate)
        );
        assert_eq!(
            state_of(Mock {
                jobs: false,
                ..Mock::default()
            })
            .await,
            plain(AppToolchestState::TooOld)
        );
        // The sign-in lapses between connecting and the first call.
        assert_eq!(
            state_of(Mock {
                signed_in: false,
                ..Mock::default()
            })
            .await,
            plain(AppToolchestState::SignIn)
        );
        // Never connected.
        let offline = status(&McpSupervisor::new(None), "at").await;
        assert_eq!(offline.state, AppToolchestState::Offline);
        assert!(offline.detail.is_some());
    }

    #[tokio::test]
    async fn a_server_that_went_away_is_offline() {
        let (sup, server) = connected(Mock::default()).await;
        server.stop().await;
        let now = status(&sup, "at").await;
        assert_eq!(now.state, AppToolchestState::Offline, "{now:?}");
    }

    #[tokio::test]
    async fn a_browser_asks_only_about_the_saved_connection() {
        let db = InstanceDb::open_in_memory();
        let err = status_of_saved(&db, &McpSupervisor::new(None), "mcp-x").await;
        assert!(err.is_err());
    }
}
