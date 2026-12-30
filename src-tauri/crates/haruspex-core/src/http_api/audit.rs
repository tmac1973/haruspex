//! What the owner API writes to the audit log (`db::audit`), and the hook
//! it writes through.
//!
//! Core knows who a request is (its [`Role`]) and from where; the
//! [`AuditSink`] the server sets on [`AuthConfig`](super::AuthConfig) adds
//! the names it knows (a device's, a user's) and stores the row. With no
//! sink set nothing is written.
//!
//! Three places write: `/api/v1/rpc/{cmd}` for the commands in
//! [`AUDITED`] (and an administrator's command refused to someone who
//! isn't one), the sign-in and pairing routes, and the throttle when it
//! locks an address out. A row carries the command and the id it acted
//! on, taken from a fixed list of argument names ([`TARGET_KEYS`]), never
//! the rest of the arguments: a secret's value, a password, a message.

use std::net::IpAddr;

use serde_json::Value;

use crate::db::AuditOutcome;
use crate::http_api::Role;

/// One thing to record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEvent {
    /// Who asked; `None` before they're signed in.
    pub role: Option<Role>,
    /// The client's address, after a trusted proxy's `X-Forwarded-For`.
    pub peer: Option<IpAddr>,
    pub action: String,
    pub target: Option<String>,
    pub outcome: AuditOutcome,
}

impl AuditEvent {
    pub fn new(
        role: Option<&Role>,
        peer: Option<IpAddr>,
        action: impl Into<String>,
        outcome: AuditOutcome,
    ) -> Self {
        Self {
            role: role.cloned(),
            peer,
            action: action.into(),
            target: None,
            outcome,
        }
    }

    pub fn with_target(mut self, target: Option<String>) -> Self {
        self.target = target;
        self
    }
}

/// Where the rows go. It must not block for long: it runs on the request.
pub trait AuditSink: Send + Sync {
    fn record(&self, event: AuditEvent);
}

/// Sign-ins (`sign_in`), pairing codes redeemed (`pair`) and throttled
/// addresses (`throttled`) are recorded by their routes; these are the RPC
/// commands that are.
pub const AUDITED: &[&str] = &[
    // Settings and the secret store.
    "settings_update_section",
    "settings_reset_defaults",
    "secret_set",
    "secret_delete",
    // Terminals, and code run on the server.
    "shell_spawn",
    "shell_restart",
    "shell_kill",
    "core_run_python",
    // Jobs.
    "db_create_job",
    "db_update_job",
    "db_delete_job",
    "db_job_set_archived",
    "db_replace_job_steps",
    "db_delete_job_run",
    "db_delete_all_job_runs",
    "jobs_run_now",
    "jobs_cancel_run",
    // MCP servers.
    "mcp_install_server",
    "mcp_uninstall_server",
    "mcp_servers_save",
    "mcp_run_setup_command",
    "mcp_start_server",
    "mcp_stop_server",
    "mcp_remote_sign_out",
    // What can't be undone.
    "db_delete_conversation",
    "db_clear_all_conversations",
    "code_session_delete",
    "memory_delete_all",
    "delete_model",
    // The server's administration (`haruspex-server`'s `admin.rs`):
    // devices, users and Remote control.
    "owner_api_apply",
    "owner_client_create",
    "owner_client_pair",
    "owner_client_revoke",
    "user_add",
    "user_remove",
    "user_set_admin",
    "user_set_password",
    "user_set_folders",
    "user_set_shell",
    "user_set_deploy",
    "deployed_app_give",
    // Guest chat: turned on or off, a guest sent away, and the link read.
    "remote_start",
    "remote_stop",
    "remote_disconnect",
    "remote_token",
];

/// The arguments a row's target may come from, first found wins: ids and
/// names of what was acted on, never a value.
pub const TARGET_KEYS: &[&str] = &[
    "section",
    "key",
    "id",
    "jobId",
    "runId",
    "serverId",
    "entryId",
    "sessionId",
    "appId",
];

/// Commands whose `name` argument is the target: the user or device made.
const NAMED: &[&str] = &["user_add", "owner_client_create"];

/// The longest target kept.
const MAX_TARGET: usize = 200;

pub fn audited(cmd: &str) -> bool {
    AUDITED.contains(&cmd)
}

/// The id `cmd` acts on, from its arguments (or their `req`).
pub fn target_of(cmd: &str, args: &Value) -> Option<String> {
    let args = args.get("req").filter(|v| v.is_object()).unwrap_or(args);
    let keys = TARGET_KEYS
        .iter()
        .copied()
        .chain(NAMED.contains(&cmd).then_some("name"));
    for key in keys {
        let text = match args.get(key) {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => continue,
        };
        return Some(text.chars().take(MAX_TARGET).collect());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_target_is_an_id_and_never_a_value() {
        assert_eq!(
            target_of(
                "secret_set",
                &json!({ "key": "mcp.github", "value": "ghp_secret" })
            )
            .as_deref(),
            Some("mcp.github")
        );
        assert_eq!(
            target_of(
                "user_set_password",
                &json!({ "id": "u1", "password": "hunter2" })
            )
            .as_deref(),
            Some("u1")
        );
        assert_eq!(
            target_of("jobs_run_now", &json!({ "jobId": 7 })).as_deref(),
            Some("7")
        );
        assert_eq!(
            target_of(
                "settings_update_section",
                &json!({ "section": "inference", "value": { "apiKey": "sk" } })
            )
            .as_deref(),
            Some("inference")
        );
        assert_eq!(
            target_of(
                "user_add",
                &json!({ "name": "bob", "password": "pw", "admin": true })
            )
            .as_deref(),
            Some("bob")
        );
        // A name is a target only where it names what was made.
        assert_eq!(
            target_of("db_create_job", &json!({ "input": { "name": "x" } })),
            None
        );
        assert_eq!(
            target_of("shell_kill", &json!({ "req": { "sessionId": 3 } })).as_deref(),
            Some("3")
        );
        let long = "x".repeat(500);
        assert_eq!(
            target_of("secret_delete", &json!({ "key": long }))
                .unwrap()
                .len(),
            MAX_TARGET
        );
    }

    #[test]
    fn the_commands_that_change_state_are_audited() {
        for cmd in [
            "settings_update_section",
            "secret_set",
            "shell_spawn",
            "db_create_job",
            "db_delete_job",
            "mcp_install_server",
            "mcp_uninstall_server",
            "owner_client_revoke",
            "user_set_password",
            "remote_start",
            "remote_token",
        ] {
            assert!(audited(cmd), "{cmd}");
        }
        for cmd in [
            "shell_write",
            "chat_send_turn",
            "settings_get_all",
            "users_list",
            "remote_status",
        ] {
            assert!(!audited(cmd), "{cmd}");
        }
    }
}
