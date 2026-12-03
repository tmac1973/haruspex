//! Declarative manifest of typed Tauri RPC commands.
//!
//! Each command registered in [`typed_commands!`] exports its argument,
//! optional `Channel<Item>` stream, and return TypeScript types via `ts-rs`,
//! and emits `rpc-manifest.json` during `cargo test --workspace export_bindings`.
//! `scripts/gen-ipc-rpc.mjs` then generates `src/lib/ipc/rpc.ts` from that
//! manifest so frontend callers use end-to-end typed `rpc.<cmd>(...)` calls
//! instead of untyped `invoke('...')`.

use crate::inference_queue::TicketDto;
use haruspex_core::settings::{SettingsSection, SettingsSnapshot};
use serde::Serialize;
use serde_json::Value;

// ---- Inference queue command argument types -------------------------------

/// Arguments for `inference_acquire`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceAcquireArgs {
    pub req_id: String,
    #[ts(type = "unknown")]
    pub consumer: Value,
    pub lane: String,
    #[ts(optional = nullable)]
    pub max_parallel: Option<u32>,
    pub window_label: String,
    #[ts(optional)]
    pub front: Option<bool>,
    #[ts(optional)]
    pub priority: Option<String>,
    #[ts(optional)]
    pub replaces: Option<String>,
}

/// Arguments for `inference_cancel`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceCancelArgs {
    pub req_id: String,
}

/// Arguments for `inference_release`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceReleaseArgs {
    pub req_id: String,
    #[ts(optional)]
    pub reserve: Option<bool>,
}

/// Arguments for `inference_release_window`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceReleaseWindowArgs {
    pub window_label: String,
}

/// Arguments for `inference_heartbeat`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceHeartbeatArgs {
    pub req_id: String,
}

// ---- Unified SQLite settings command argument types -----------------------

/// Arguments for `settings_get_section`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct SettingsGetSectionArgs {
    pub section: SettingsSection,
}

/// Arguments for `settings_update_section`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct SettingsUpdateSectionArgs {
    pub section: SettingsSection,
    #[ts(type = "Record<string, unknown>")]
    pub payload: Value,
}

/// Optional JSON object returned by `settings_get_section`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct SettingsSectionPayload(#[ts(type = "Record<string, unknown> | null")] pub Option<Value>);

// ---- Manifest representation & macro --------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcChannelSpec {
    pub param: &'static str,
    pub item: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcCommandSpec {
    pub name: &'static str,
    pub args: Option<String>,
    pub channel: Option<RpcChannelSpec>,
    pub ret: String,
    pub imports: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcManifest {
    pub commands: Vec<RpcCommandSpec>,
}

#[allow(dead_code)]
fn ts_type_name<T: ts_rs::TS>() -> String {
    let name = T::name(&ts_rs::Config::default());
    if name == "null" {
        "void".to_string()
    } else {
        name
    }
}

#[allow(dead_code)]
fn collect_named_imports<T: ts_rs::TS + 'static>(out: &mut Vec<String>) {
    let cfg = ts_rs::Config::default();
    if let Some(path) = T::output_path() {
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            let name = stem.to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    for dep in T::dependencies(&cfg) {
        if let Some(stem) = dep.output_path.file_stem().and_then(|s| s.to_str()) {
            let name = stem.to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
}

/// Declare typed Tauri commands for `rpc-manifest.json` generation.
///
/// Supported forms:
/// - `cmd_name() -> ReturnType;` (zero-argument command)
/// - `cmd_name(ArgsType) -> ReturnType;` (plain command)
/// - `cmd_name(ArgsType, channelParam: Channel<ItemType>) -> ReturnType;` (streaming command)
macro_rules! typed_commands {
    (
        $(
            $name:ident ( $($args:ty)? $(, $chan_param:ident : Channel<$chan_item:ty>)? ) -> $ret:ty ;
        )*
    ) => {
        #[allow(dead_code, unused_assignments, unused_mut)]
        pub fn build_manifest() -> RpcManifest {
            let mut commands = Vec::new();
            $(
                {
                    let mut imports = Vec::new();
                    let mut args: Option<String> = None;
                    $(
                        args = Some(ts_type_name::<$args>());
                        collect_named_imports::<$args>(&mut imports);
                    )?
                    let mut channel: Option<RpcChannelSpec> = None;
                    $(
                        channel = Some(RpcChannelSpec {
                            param: stringify!($chan_param),
                            item: ts_type_name::<$chan_item>(),
                        });
                        collect_named_imports::<$chan_item>(&mut imports);
                    )?
                    let ret = ts_type_name::<$ret>();
                    collect_named_imports::<$ret>(&mut imports);
                    imports.sort();
                    commands.push(RpcCommandSpec {
                        name: stringify!($name),
                        args,
                        channel,
                        ret,
                        imports,
                    });
                }
            )*
            RpcManifest { commands }
        }
    };
}

typed_commands! {
    inference_acquire(InferenceAcquireArgs) -> TicketDto;
    inference_cancel(InferenceCancelArgs) -> ();
    inference_release(InferenceReleaseArgs) -> ();
    inference_release_window(InferenceReleaseWindowArgs) -> ();
    inference_heartbeat(InferenceHeartbeatArgs) -> ();
    inference_queue_snapshot() -> Vec<TicketDto>;
    settings_load_all() -> SettingsSnapshot;
    settings_get_section(SettingsGetSectionArgs) -> SettingsSectionPayload;
    settings_update_section(SettingsUpdateSectionArgs) -> ();
    settings_reset_defaults() -> ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Export `rpc-manifest.json` alongside `ts-rs` bindings whenever
    /// `cargo test --workspace export_bindings` runs.
    #[test]
    fn export_bindings_rpc_manifest() {
        let dir = std::env::var_os("TS_RS_EXPORT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("bindings"));
        std::fs::create_dir_all(&dir).expect("create TS_RS_EXPORT_DIR");
        let manifest = build_manifest();
        let json = serde_json::to_string_pretty(&manifest).expect("serialize rpc manifest");
        std::fs::write(dir.join("rpc-manifest.json"), format!("{json}\n"))
            .expect("write rpc-manifest.json");
    }
}
