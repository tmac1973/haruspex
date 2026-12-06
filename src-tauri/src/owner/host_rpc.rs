//! The desktop's own commands for a browser on `/api/v1/rpc/{cmd}`
//! (`haruspex_core::http_api::HostRpc`): saved voices, notebook backups and
//! the diagnostics bundle, which live in this crate rather than in core.
//!
//! A browser can't name a path on this computer, so the commands that read
//! or write a file take a staged file's id instead (`staging.rs`): the
//! browser uploads to `/api/v1/upload/staged` first, or downloads from
//! `/api/v1/media/staged/{id}` after.

use haruspex_core::http_api::{HostRpc, HostRpcAccess, HostRpcFuture};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::staging;
use crate::db::{Database, RestoreMode};
use crate::video::binaries::BinaryOverrides;

pub struct AppHostRpc(pub AppHandle);

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("Invalid RPC arguments: {e}"))
}

fn to_json<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct VoiceId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceRefText {
    id: String,
    ref_text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceAddUpload {
    upload: String,
    name: String,
    consent: bool,
    #[serde(default)]
    overrides: BinaryOverrides,
}

#[derive(Deserialize)]
struct Upload {
    upload: String,
}

#[derive(Deserialize)]
struct RestoreUpload {
    upload: String,
    mode: RestoreMode,
}

#[derive(Deserialize)]
struct McpLogs {
    id: String,
}

#[derive(Deserialize)]
struct Lines {
    lines: Vec<String>,
}

const COMMANDS: &[(&str, HostRpcAccess)] = &[
    ("voices_list", HostRpcAccess::Read),
    ("voice_set_ref_text", HostRpcAccess::Drive),
    ("voice_delete", HostRpcAccess::Drive),
    ("voice_add_upload", HostRpcAccess::Drive),
    ("notebook_backup_stage", HostRpcAccess::Drive),
    ("notebook_backup_inspect_upload", HostRpcAccess::Drive),
    ("notebook_backup_restore_upload", HostRpcAccess::Drive),
    ("get_diagnostics", HostRpcAccess::Read),
    ("mcp_server_logs", HostRpcAccess::Read),
    ("feedback_redact", HostRpcAccess::Read),
];

impl HostRpc for AppHostRpc {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        COMMANDS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a)
    }

    fn call(&self, cmd: &str, args: Value) -> HostRpcFuture {
        let app = self.0.clone();
        let cmd = cmd.to_string();
        Box::pin(async move { call(app, &cmd, args).await })
    }
}

async fn call(app: AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    match cmd {
        "voices_list" => crate::voices::voices_list(app).and_then(to_json),
        "voice_set_ref_text" => {
            let a: VoiceRefText = parse(args)?;
            crate::voices::voice_set_ref_text(app, a.id, a.ref_text).and_then(to_json)
        }
        "voice_delete" => {
            let a: VoiceId = parse(args)?;
            crate::voices::voice_delete(app, a.id).map(|()| Value::Null)
        }
        "voice_add_upload" => {
            let a: VoiceAddUpload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            let voice = crate::voices::voice_add_file(
                app,
                path.to_string_lossy().into_owned(),
                a.name,
                a.consent,
                a.overrides,
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(voice)
        }
        "notebook_backup_stage" => {
            let (id, path) = staging::reserve_in(&staging::dir(&app)?, "backup.zip");
            let counts = crate::notebook_files::backup::notebook_backup_create(
                app.clone(),
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
            )
            .await?;
            Ok(json!({ "id": id, "counts": counts }))
        }
        "notebook_backup_inspect_upload" => {
            let a: Upload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            crate::notebook_files::backup::notebook_backup_inspect(
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
            )
            .await
            .and_then(to_json)
        }
        "notebook_backup_restore_upload" => {
            let a: RestoreUpload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            let result = crate::notebook_files::backup::notebook_backup_restore(
                app.clone(),
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
                a.mode,
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(result)
        }
        "get_diagnostics" => {
            let d = crate::feedback::get_diagnostics(
                app.clone(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
            )
            .await
            .map_err(|()| "Couldn't gather the diagnostics.".to_string())?;
            to_json(d)
        }
        "mcp_server_logs" => {
            let a: McpLogs = parse(args)?;
            let lines =
                crate::integrations::mcp::commands::mcp_server_logs(app.state(), a.id).await?;
            to_json(lines)
        }
        // The browser's own lines, made fit for a public issue. Secrets kept
        // inline in its settings aren't taken from it: a browser has none.
        "feedback_redact" => {
            let a: Lines = parse(args)?;
            to_json(crate::feedback::feedback_redact(a.lines, None))
        }
        _ => Err(format!("Unknown RPC command: {cmd}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_an_arm() {
        // The `_` arm answers "Unknown", so a listed command without its own
        // arm would fail every call. Each name appears in `call` as a match arm.
        let src = include_str!("host_rpc.rs");
        let body = src.split("async fn call(").nth(1).unwrap();
        for (cmd, _) in COMMANDS {
            assert!(body.contains(&format!("\"{cmd}\" =>")), "{cmd}");
        }
    }
}
