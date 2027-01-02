//! Declarative manifest of typed Tauri RPC commands.
//!
//! Each command registered in [`typed_commands!`] exports its argument,
//! optional `Channel<Item>` stream, and return TypeScript types via `ts-rs`,
//! and emits `rpc-manifest.json` during `cargo test --workspace export_bindings`.
//! `scripts/gen-ipc-rpc.mjs` then generates `src/lib/ipc/rpc.ts` from that
//! manifest so frontend callers use end-to-end typed `rpc.<cmd>(...)` calls
//! instead of untyped `invoke('...')`.

use crate::app_update::{AppUpdateOffer, AppUpdateProgress};
use crate::code_tools::background::BgProcess;
use crate::code_tools::checkpoints::{RewindFile, RewindReport};
use crate::code_tools::git::CodeForkMode;
use crate::inference_queue::TicketDto;
use crate::tasks::BackgroundTask;
use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnAck, ChatTurnLive};
use haruspex_core::code::{CodeSendTurnRequest, CodeTurnAck, CodeTurnLive, CodeTurnOutcome};
use haruspex_core::db::{
    CodeSessionMetaPatch, CodeSessionPr, CodeSessionRow, CodeSessionSaved, CodeSessionSummary,
    ConversationSummary, ConversationWithMessages, ImageRow, MessageInput,
};
use haruspex_core::events::CoreEvent;
use haruspex_core::generation_spend::{
    GenerationSpend, GenerationSpendAdoptArgs, GenerationSpendRecordArgs,
};
use haruspex_core::image_ops::checks::CheckReport;
use haruspex_core::image_ops::ops::NormalizeResult;
use haruspex_core::image_ops::profile::{AssetKind, Background, NormalizeProfile};
use haruspex_core::image_ops::stats::ImageStats;
use haruspex_core::inference::{BackendDescriptor, InferenceTlsMode, StreamChunk, Wire};
use haruspex_core::jobs::ActiveJobRun;
use haruspex_core::services::home::HomeDashboardSnapshot;
use haruspex_core::services::{HostFolderCreateArgs, HostFolderListArgs, HostFolderListing};
use haruspex_core::settings::{SettingsSection, SettingsSnapshot};
use haruspex_core::shell::{ShellSendTurnRequest, ShellTurnAck, ShellTurnOutcome};
use haruspex_core::tools::native::python::PythonExecutionResult;
use haruspex_services::app_toolchest::existing::{DeployAdoptArgs, DeployFolderArgs};
use haruspex_services::app_toolchest::provision::{
    DeployOperationArgs, DeployProvisionArgs, DeployProvisioned,
};
use haruspex_services::app_toolchest::publish::DeployPublishArgs;
use haruspex_services::app_toolchest::targets::{DeployChanged, DeploySessionArgs};
use haruspex_services::app_toolchest::upload::DeployPushArgs;
use haruspex_services::backup::drive::{DriveAccount, Probe as DriveProbe};
use haruspex_services::backup::s3::Probe as S3Probe;
use haruspex_services::backup::sftp::Probe as SftpProbe;
use haruspex_services::backup::staged::{
    Outcome as BackupRestoreOutcome, Summary as BackupSummary,
};
use haruspex_services::camera::aim::{CameraAimResult, CameraPosition};
use haruspex_services::camera::commands::CameraListenResult;
use haruspex_services::camera::onvif::discovery::DiscoveredCamera;
use haruspex_services::camera::onvif::OnvifConnection;
use haruspex_services::camera::reference::{Light, References};
use haruspex_services::camera::rpc_args::*;
use haruspex_services::camera::usb::UsbDevices;
use haruspex_services::camera::watcher::CameraWatchStatus;
use haruspex_services::camera::{CameraCaps, OnvifPreset, PtzCalibration};
use haruspex_services::code::github_pr::fix::FixTake;
use haruspex_services::code::github_pr::ops::{
    CodePrFindArgs, CodePrLinkArgs, CodePrSessionArgs, CodePrSwitchArgs, CodePrTakeFixArgs,
};
use haruspex_services::code::project::{CodeProjectCreateArgs, CodeProjectMade};
use haruspex_services::command_sandbox::SandboxProbe;
use haruspex_services::db::CameraEvent;
use haruspex_services::image_engine::ImageEngineStatus;
use haruspex_services::mcp::server_config::McpServerConfig;
use haruspex_services::proxy::ProxyConfig;
use haruspex_services::skills::agents_md::AgentsMd;
use haruspex_services::skills::catalog::{
    SkillDoc, SkillNameArgs, SkillReadArgs, SkillRestoreArgs, SkillSummary, SkillsListArgs,
};
use haruspex_services::skills::project::{
    ProjectInstructions, SkillsAgentsMdArgs, SkillsProjectInfoArgs, SkillsProjectRootArgs,
};
use haruspex_services::skills::shipped::ShippedSkill;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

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

/// Arguments for `editor_check_files`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EditorCheckFilesArgs {
    pub paths: Vec<String>,
}

/// Arguments for `inference_cancel`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceCancelArgs {
    pub req_id: String,
}

/// Arguments for `image_rehydrate_local`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ImageRehydrateLocalArgs {
    pub conversation_id: String,
    pub hashes: Vec<String>,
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

/// Arguments for `preview_snapshot` and `preview_console`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PreviewSessionArgs {
    pub session_id: String,
}

/// Arguments for `preview_act`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PreviewActArgs {
    pub session_id: String,
    pub action: haruspex_services::preview::PageAction,
}

/// Arguments for `preview_frame`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PreviewFrameArgs {
    pub frame: crate::preview::snapshot::PreviewFrame,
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
    /// A browser page's id, which the event of the change carries. A window
    /// gives none: the command says it was one.
    #[ts(optional)]
    pub by: Option<String>,
}

/// Optional JSON object returned by `settings_get_section`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct SettingsSectionPayload(#[ts(type = "Record<string, unknown> | null")] pub Option<Value>);

// ---- Conversation & message DB command argument types ---------------------

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbSearchConversationsArgs {
    pub query: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbConversationIdArgs {
    pub id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct AudioHashArgs {
    pub hash: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbConversationTitleArgs {
    pub id: String,
    pub title: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbSaveMessageArgs {
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    #[ts(optional = nullable)]
    pub tool_calls: Option<String>,
    #[ts(optional = nullable)]
    pub tool_call_id: Option<String>,
    #[ts(optional = nullable)]
    pub steps: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbUpdateLastMessageStepsArgs {
    pub conversation_id: String,
    #[ts(optional = nullable)]
    pub steps: Option<String>,
}

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct DbReplaceMessagesArgs {
    #[ts(rename = "conversationId")]
    pub conversation_id: String,
    pub messages: Vec<MessageInput>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DbTruncateMessagesArgs {
    pub conversation_id: String,
    #[ts(type = "number")]
    pub keep: i64,
}

// ---- Code session, checkpoint & background process argument types ---------

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeSessionCreateArgs {
    pub root: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
    #[ts(optional = nullable)]
    pub backend: Option<String>,
    #[ts(optional = nullable)]
    pub effort: Option<String>,
    #[ts(optional)]
    pub worktree: Option<bool>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeSessionIdArgs {
    pub id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeSessionSaveArgs {
    pub id: String,
    pub thread: String,
    #[ts(optional = nullable)]
    pub title: Option<String>,
    #[ts(optional = nullable, type = "number | null")]
    pub notices_seen_at: Option<i64>,
    #[ts(optional = nullable)]
    pub agent_branch: Option<String>,
    /// The version the thread is based on: the `updated_at` it was read or
    /// last saved at.
    #[ts(optional = nullable, type = "number | null")]
    pub base: Option<i64>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeSessionSetRootArgs {
    pub id: String,
    pub root: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct CodeSessionUpdateMetaArgs {
    pub id: String,
    pub patch: CodeSessionMetaPatch,
}

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct CodeSessionForkArgs {
    pub id: String,
    pub at: usize,
    pub mode: CodeForkMode,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeCheckpointPathsArgs {
    pub session_id: String,
    #[ts(type = "number")]
    pub turn_at: i64,
    pub workdir: String,
    pub paths: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeCheckpointPlanArgs {
    pub session_id: String,
    #[ts(type = "number")]
    pub at: i64,
    pub workdir: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeCheckpointRewindArgs {
    pub session_id: String,
    #[ts(type = "number")]
    pub at: i64,
    pub workdir: String,
    pub restore: bool,
    pub overwrite: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeBgStatusArgs {
    #[ts(optional = nullable)]
    pub owner: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeBgStopArgs {
    pub id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeBgTailArgs {
    pub id: String,
    /// The most to read, from the end; 8 KB when it isn't given.
    #[ts(optional = nullable, type = "number")]
    pub bytes: Option<u64>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeBgStopOwnerArgs {
    pub owner: String,
}

// ---- Rust HTTP/SSE inference command argument types -----------------------

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct InferenceCompleteArgs {
    #[ts(optional = nullable, rename = "requestId")]
    pub request_id: Option<String>,
    pub url: String,
    pub headers: HashMap<String, String>,
    #[ts(type = "Record<string, unknown>")]
    pub body: Value,
    #[ts(optional = nullable)]
    pub model: Option<String>,
    #[ts(optional = nullable, rename = "tlsMode")]
    pub tls_mode: Option<InferenceTlsMode>,
    #[ts(optional = nullable, rename = "maxRetries")]
    pub max_retries: Option<u32>,
    #[ts(optional = nullable)]
    pub wire: Option<Wire>,
}

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct InferenceStreamStartArgs {
    #[ts(rename = "streamId")]
    pub stream_id: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    #[ts(type = "Record<string, unknown>")]
    pub body: Value,
    #[ts(optional = nullable)]
    pub model: Option<String>,
    #[ts(optional = nullable, rename = "tlsMode")]
    pub tls_mode: Option<InferenceTlsMode>,
    #[ts(optional = nullable, rename = "maxRetries")]
    pub max_retries: Option<u32>,
    #[ts(optional = nullable)]
    pub wire: Option<Wire>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct InferenceStreamCancelArgs {
    pub stream_id: String,
}

#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct InferenceResolveDescriptorArgs {
    #[ts(type = "Record<string, unknown>")]
    pub input: Value,
}

/// Raw OpenAI-compatible JSON completion response returned by `inference_complete`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct InferenceCompleteResponse(#[ts(type = "Record<string, unknown>")] pub Value);

// ---- Skills, folders, secrets and image tools ------------------------------
//
// Some derive only `TS`, and name their fields with `ts(...)`.

/// Arguments for `models_wizard_mtp`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ModelsWizardMtpArgs {
    pub model_id: String,
    #[ts(type = "number | null")]
    pub vram_mb: Option<u64>,
    pub context_size: u32,
}

/// Arguments for `models_ram_offload_context`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ModelsRamOffloadContextArgs {
    pub model_id: String,
    #[ts(type = "number | null")]
    pub vram_mb: Option<u64>,
    pub mtp: bool,
    pub mmproj_on_cpu: bool,
    pub parallel: u32,
    pub kv_cache_quant: String,
}

/// Arguments for `backup_inspect` and `backup_list`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct BackupPathArgs {
    pub path: String,
}

/// Arguments for `backup_restore_stage`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct BackupRestoreStageArgs {
    pub path: String,
    /// Opens the backup's saved secrets; none leaves them out.
    pub passphrase: Option<String>,
}

/// Arguments for `backup_drive_sign_in`: where to keep the sign-in, and the
/// client to sign in with.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupDriveSignInArgs {
    /// The secret reference the sign-in goes under.
    pub token_ref: String,
    /// A client from a client file.
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    /// The Google Workspace card's sign-in, whose own app to use instead.
    pub from_server: Option<String>,
}

/// Arguments for `backup_drive_sign_in_cancel`: the sign-in to stop.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupDriveSignInCancelArgs {
    /// The secret reference the waiting sign-in would go under.
    pub token_ref: String,
}

/// Arguments for `backup_drive_probe` and `backup_drive_list`: a job's Drive
/// settings.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupDriveArgs {
    /// The folder's name; none is "Haruspex backups".
    pub folder: Option<String>,
    /// The signed-in account, for messages.
    pub account: Option<String>,
    /// The secret reference the sign-in is under.
    pub token_ref: Option<String>,
}

/// Arguments for `backup_drive_restore_stage`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupDriveRestoreStageArgs {
    pub folder: Option<String>,
    pub account: Option<String>,
    pub token_ref: Option<String>,
    /// The backup's file name.
    pub name: String,
    /// Opens the backup's saved secrets; none leaves them out.
    pub passphrase: Option<String>,
}

/// Arguments for `backup_s3_probe` and `backup_s3_list`: a job's S3 settings.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupS3Args {
    pub endpoint: String,
    /// The region requests are signed for; none is `us-east-1`.
    pub region: Option<String>,
    pub bucket: String,
    /// What each backup's key starts with; may be empty.
    pub prefix: String,
    pub access_key: String,
    /// The secret reference the secret key is under.
    pub secret_key_ref: Option<String>,
}

/// Arguments for `backup_s3_restore_stage`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupS3RestoreStageArgs {
    pub endpoint: String,
    pub region: Option<String>,
    pub bucket: String,
    pub prefix: String,
    pub access_key: String,
    pub secret_key_ref: Option<String>,
    /// The backup's file name, without the prefix.
    pub name: String,
    /// Opens the backup's saved secrets; none leaves them out.
    pub passphrase: Option<String>,
}

/// Arguments for `backup_sftp_probe`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupSftpProbeArgs {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    /// The folder on the server; relative ones start in the user's home.
    pub path: String,
    pub key_file: String,
    /// The secret reference the key's passphrase is under, when it has one.
    pub key_passphrase_ref: Option<String>,
}

/// Arguments for `backup_sftp_list`: a job's SFTP settings.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupSftpListArgs {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub path: String,
    pub key_file: String,
    pub key_passphrase_ref: Option<String>,
    /// The host key fingerprint the job trusts; a server showing another is refused.
    pub host_key: String,
}

/// Arguments for `backup_sftp_restore_stage`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct BackupSftpRestoreStageArgs {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub path: String,
    pub key_file: String,
    pub key_passphrase_ref: Option<String>,
    pub host_key: String,
    /// The backup's file name in the folder on the server.
    pub name: String,
    /// Opens the backup's saved secrets; none leaves them out.
    pub passphrase: Option<String>,
}

/// Arguments for `folder_open`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct FolderOpenArgs {
    pub path: String,
}

/// Arguments for `secret_get`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct SecretKeyArgs {
    pub key: String,
}

/// Arguments for `image_normalize`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct ImageNormalizeArgs {
    pub bytes: Vec<u8>,
    pub profile: NormalizeProfile,
    pub kind: AssetKind,
}

/// Arguments for `image_check`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct ImageCheckArgs {
    pub stats: ImageStats,
    pub profile: NormalizeProfile,
    pub kind: AssetKind,
}

/// Arguments for `image_contact_sheet`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct ImageContactSheetArgs {
    pub images: Vec<Vec<u8>>,
    pub cell: u32,
}

/// Arguments for `image_extract_palette`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct ImageExtractPaletteArgs {
    pub bytes: Vec<u8>,
    pub count: u32,
    pub background: Option<Background>,
}

/// Arguments for `image_effective_profile`.
#[derive(ts_rs::TS)]
#[ts(export)]
#[allow(dead_code)]
pub struct ImageEffectiveProfileArgs {
    pub profile: NormalizeProfile,
    pub kind: AssetKind,
}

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
    struct Collector<'a>(&'a mut Vec<String>);
    impl ts_rs::TypeVisitor for Collector<'_> {
        fn visit<U: ts_rs::TS + 'static + ?Sized>(&mut self) {
            if let Some(path) = U::output_path() {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let name = stem.to_string();
                    if !self.0.contains(&name) {
                        self.0.push(name);
                    }
                }
            }
            U::visit_generics(self);
        }
    }
    use ts_rs::TypeVisitor;
    Collector(out).visit::<T>();
}

// ---- Commands moved off raw invoke() (issue #2040) ------------------------
/// Arguments for `open_url`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct OpenUrlArgs {
    pub url: String,
}

/// Arguments for `notebook_file_store_path`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct NotebookFileStorePathArgs {
    pub path: String,
}

/// Arguments for `notebook_file_store_agent`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct NotebookFileStoreAgentArgs {
    pub workdir: Option<String>,
    pub path: String,
}

/// Arguments for `notebook_file_path` and `notebook_file_from_image`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct NotebookFileHashArgs {
    pub hash: String,
}

/// Arguments for `notebook_file_open`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct NotebookFileOpenArgs {
    pub hash: String,
    pub name: String,
}

/// Arguments for `notebook_file_save_as`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct NotebookFileSaveAsArgs {
    pub hash: String,
    pub path: String,
}

/// Arguments for `start_server`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct StartServerArgs {
    pub model_path: String,
    pub ctx_size: u32,
    #[ts(optional = nullable)]
    pub extra_args: Option<Vec<String>>,
    #[ts(optional = nullable)]
    pub mtp: Option<bool>,
    #[ts(optional = nullable)]
    pub mmproj_on_cpu: Option<bool>,
    #[ts(optional = nullable)]
    pub ram_offload: Option<bool>,
    #[ts(optional = nullable)]
    pub parallel: Option<u32>,
    #[ts(optional = nullable)]
    pub kv_cache_quant: Option<String>,
}

/// Arguments for `recommended_context_size`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct RecommendedContextSizeArgs {
    pub model_id: String,
    #[ts(type = "number | null", optional)]
    pub vram_mb: Option<u64>,
    #[ts(optional = nullable)]
    pub mtp: Option<bool>,
    #[ts(optional = nullable)]
    pub mmproj_on_cpu: Option<bool>,
    #[ts(optional = nullable)]
    pub ram_offload: Option<bool>,
    #[ts(optional = nullable)]
    pub parallel: Option<u32>,
    #[ts(optional = nullable)]
    pub kv_cache_quant: Option<String>,
}

/// Arguments for `get_active_model_path`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ActiveModelPathArgs {
    #[ts(optional = nullable)]
    pub preferred_filename: Option<String>,
}

/// Arguments for `import_model`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ImportModelArgs {
    pub path: String,
}

/// Arguments for `mcp_remote_sign_in`, `mcp_remote_sign_out`, `mcp_connect_remote_server` and `mcp_start_server`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpConfigProxyArgs {
    pub config: McpServerConfig,
    #[ts(optional = nullable)]
    pub proxy: Option<ProxyConfig>,
}

/// Arguments for `app_toolchest_probe`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct AppToolchestProbeArgs {
    pub url: String,
}

/// Arguments for `app_toolchest_status`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct AppToolchestStatusArgs {
    /// The connection's MCP server.
    pub id: String,
}

/// Arguments for `mcp_probe_companion`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpProbeCompanionArgs {
    pub id: String,
    #[ts(optional = nullable)]
    pub entry_id: Option<String>,
}

/// Arguments for `mcp_list_tools`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpListToolsArgs {
    pub id: String,
    #[ts(optional = nullable)]
    pub label: Option<String>,
}

/// Arguments for `mcp_question_next`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct McpQuestionNextArgs {
    pub request: haruspex_services::mcp::types::McpInputRequest,
    /// The server's name, as Settings → MCP servers shows it.
    pub server: String,
    /// The user's answers so far, each as `coreAnswerText` gives it.
    pub answers: Vec<String>,
}

/// Arguments for `mcp_server_logs` and `mcp_clear_server_logs`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpIdArgs {
    pub id: String,
}

/// Arguments for `mcp_existing_dirs`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpExistingDirsArgs {
    pub paths: Vec<String>,
}

/// Arguments for `mcp_calls_in_flight`, `mcp_update_rollback` and `mcp_update_commit`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpServerIdArgs {
    pub server_id: String,
}

/// Arguments for `mcp_run_setup_command`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpRunSetupCommandArgs {
    pub config: McpServerConfig,
    pub args: Vec<String>,
    #[ts(optional = nullable)]
    pub proxy: Option<ProxyConfig>,
}

/// Arguments for `mcp_install_addon`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpInstallAddonArgs {
    pub entry_id: String,
    #[ts(type = "number")]
    pub step_index: usize,
    pub target_dir: String,
    #[ts(optional = nullable)]
    pub proxy: Option<ProxyConfig>,
}

/// Arguments for `mcp_update_swap`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpUpdateSwapArgs {
    pub entry_id: String,
    pub server_id: String,
}

/// Arguments for `mcp_update_stage`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpUpdateStageArgs {
    pub entry_id: String,
    pub server_id: String,
    #[ts(optional = nullable)]
    pub proxy: Option<ProxyConfig>,
}

/// Arguments for `shell_pending_command` and `shell_get_context`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PtySessionArgs {
    pub session_id: u32,
}

/// Arguments for `shell_integration_hook`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ShellIntegrationHookArgs {
    pub shell: String,
}

/// Arguments for `shell_write`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ShellWriteArgs {
    pub session_id: u32,
    pub data: String,
}

/// Arguments for `shell_get_recent_commands`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ShellRecentCommandsArgs {
    pub session_id: u32,
    #[ts(type = "number")]
    pub limit: usize,
    #[ts(type = "number | null", optional)]
    pub pending_from: Option<u64>,
}

/// Arguments for `shell_output_since`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct ShellOutputSinceArgs {
    pub session_id: u32,
    #[ts(type = "number")]
    pub from: u64,
}

/// Arguments for `code_write_overflow`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CodeWriteOverflowArgs {
    pub content: String,
}

/// Arguments for `fs_path_exists`, `fs_find_available_path`, `fs_read_text_full`,
/// `fs_picture_base64` and `fs_read_image`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsWorkdirPathArgs {
    pub workdir: String,
    pub rel_path: String,
}

/// Arguments for `fs_write_text`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsWriteTextArgs {
    pub workdir: String,
    pub rel_path: String,
    pub content: String,
    #[ts(optional = nullable)]
    pub overwrite: Option<bool>,
}

/// Arguments for `fs_move_in_workdir`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsMoveArgs {
    pub workdir: String,
    pub from_rel: String,
    pub to_rel: String,
}

/// Arguments for `code_checkout_find`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct CheckoutFindArgs {
    pub repo: String,
    pub roots: Vec<String>,
}

/// Arguments for `fs_write_text_absolute`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsWriteTextAbsoluteArgs {
    pub path: String,
    pub content: String,
    #[ts(optional = nullable)]
    pub overwrite: Option<bool>,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `fs_edit_text_absolute`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsEditTextAbsoluteArgs {
    pub path: String,
    pub old_str: String,
    pub new_str: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `fs_edit_text`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsEditTextArgs {
    pub workdir: String,
    pub rel_path: String,
    pub old_str: String,
    pub new_str: String,
}

/// Arguments for `fs_download_url`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FsDownloadUrlArgs {
    pub workdir: String,
    pub url: String,
    pub rel_path: String,
    #[ts(optional = nullable)]
    pub overwrite: Option<bool>,
}

/// Arguments for `start_recording`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceDeviceArgs {
    #[ts(optional = nullable)]
    pub device_name: Option<String>,
}

/// Arguments for `voice_listen_start`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceListenStartArgs {
    #[ts(optional = nullable)]
    pub device_name: Option<String>,
    pub model: haruspex_services::stt::SpeechModel,
    pub language: String,
}

/// Arguments for `voice_listen_hold`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceListenHoldArgs {
    pub hold: bool,
}

/// Arguments for `voice_conversation_start`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceConversationStartArgs {
    #[ts(optional = nullable)]
    pub device_name: Option<String>,
    #[ts(optional = nullable)]
    pub output_device: Option<String>,
    /// Settings → Audio → Conversation voice.
    pub voice: String,
    /// The one Kokoro speaks in.
    pub tts_voice: String,
    pub speech_model: haruspex_services::stt::SpeechModel,
    pub speech_language: String,
    pub turn_model_path: String,
}

/// Arguments for `pocket_tts_download`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PocketTtsDownloadArgs {
    /// Settings → Audio → Conversation voice.
    pub voice: String,
}

/// Arguments for `pocket_tts_cloning_model_add`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PocketTtsCloningModelAddArgs {
    pub path: String,
}

/// Arguments for `pocket_tts_voice_copy`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct PocketTtsVoiceCopyArgs {
    pub id: String,
}

/// Arguments for `voice_conversation_say`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceConversationSayArgs {
    pub id: u32,
    pub text: String,
}

/// Arguments for `voice_conversation_hold`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct VoiceConversationHoldArgs {
    pub hold: bool,
}

/// Arguments for `speech_to_text_ready`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct SpeechToTextReadyArgs {
    pub model: haruspex_services::stt::SpeechModel,
    pub language: String,
}

/// Arguments for `speech_to_text_transcribe`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct SpeechToTextTranscribeArgs {
    pub audio: Vec<u8>,
    pub model: haruspex_services::stt::SpeechModel,
    pub language: String,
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

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct JobsRunNowArgs {
    #[ts(type = "number")]
    pub job_id: i64,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub trigger: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct JobsCancelRunArgs {
    #[ts(type = "number")]
    pub run_id: i64,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendTurnArgs {
    pub req: ChatSendTurnRequest,
    /// What only a Desktop window sends with its turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub desktop: Option<crate::webview_delegates::DesktopTurnOptions>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreEphemeralTurnArgs {
    pub req: haruspex_core::chat::CoreEphemeralTurnRequest,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreEphemeralCancelArgs {
    pub request_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatSteerTurnArgs {
    pub conversation_id: String,
    pub message: String,
    /// Pictures attached to the message, as data URLs.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub interrupts: Option<bool>,
}

/// Arguments for `model_judge_reply`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ModelJudgeReplyArgs {
    pub request_id: String,
    /// What `runJudgeHeadless` returns: a serialized verdict, or `{ error }`.
    #[ts(type = "unknown")]
    pub verdict: Value,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatConversationIdArgs {
    pub conversation_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnRunningArgs {
    pub conversation_id: String,
    pub turn_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct NotebookChatSendArgs {
    pub notebook_id: String,
    pub content: String,
    /// The reply is read aloud (`ChatSendTurnRequest.spoken`).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub spoken: Option<bool>,
    /// What only a Desktop window sends with its turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub desktop: Option<crate::webview_delegates::DesktopTurnOptions>,
    /// Sent for a paired client (Remote control): the turn always gets a
    /// step limit, since nobody at this computer is watching it.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub remote: Option<bool>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreExternalToolReplyArgs {
    pub request_id: String,
    pub ok: bool,
    pub content: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
    /// Pictures for the model to look at, each `{ label, dataUrl }`.
    #[serde(default)]
    #[ts(optional = nullable, type = "Array<{ label: string; dataUrl: string }>")]
    pub model_images: Option<Vec<Value>>,
    /// The background task the tool started: its card goes on the step.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub task: Option<haruspex_core::events::StepTask>,
    /// The user closed a question the tool asked, which stops the turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub stop_turn: Option<bool>,
}

/// Arguments for `core_external_tool_progress`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreExternalToolProgressArgs {
    pub request_id: String,
    /// What the tool is doing now ("Drawing… 12 s"), shown on its step.
    pub line: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreInteractionReplyArgs {
    pub request_id: String,
    pub ok: bool,
    #[ts(type = "unknown")]
    pub payload: Value,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub error: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellSendTurnArgs {
    pub req: ShellSendTurnRequest,
    /// What only a Desktop window sends with its turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub desktop: Option<crate::webview_delegates::DesktopTurnOptions>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellSessionIdArgs {
    pub session_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellTurnRunningArgs {
    pub session_id: String,
    pub turn_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSendTurnArgs {
    pub req: CodeSendTurnRequest,
    /// What only a Desktop window sends with its turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub desktop: Option<crate::webview_delegates::DesktopTurnOptions>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSteerTurnArgs {
    pub session_id: String,
    pub message: String,
    /// Pictures attached to the message, as data URLs.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub interrupts: Option<bool>,
}

/// Arguments for `shell_steer_turn`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellSteerTurnArgs {
    pub session_id: String,
    pub message: String,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub interrupts: Option<bool>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeTurnOutcomeArgs {
    pub session_id: String,
    /// The session's latest turn when it isn't given.
    #[ts(optional)]
    pub turn_id: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSubtaskNoticeTakeArgs {
    pub session_id: String,
    pub subtask_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeNoticeFollowArgs {
    pub session_id: String,
    pub turn_id: String,
    pub following: bool,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSubtaskIdArgs {
    pub subtask_id: String,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSubtaskIdsArgs {
    pub subtask_ids: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreRunPythonArgs {
    pub session_id: String,
    pub code: String,
    pub workdir: Option<String>,
    pub timeout_secs: Option<f64>,
    pub allow_network: Option<bool>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreResetPythonArgs {
    pub session_id: String,
}

/// Arguments for `task_list`: every task, or one owner's.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct TaskListArgs {
    #[ts(optional = nullable)]
    pub owner: Option<String>,
}

/// Arguments for `task_cancel`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct TaskIdArgs {
    pub id: String,
}

// ---- Settings → Integrations ----------------------------------------------

/// Arguments for `email_test_connection` and `email_test_smtp`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailAccountArgs {
    pub account: haruspex_services::email::auth::EmailAccount,
}

/// Arguments for `email_pictures`.
// No Serialize: `ProxyConfig` has none, and only its TypeScript is needed.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailPicturesArgs {
    pub urls: Vec<String>,
    #[ts(optional = nullable)]
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

/// Arguments for `email_mark_read`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailMessageArgs {
    pub account: haruspex_services::email::auth::EmailAccount,
    pub message_id: String,
}

/// Arguments for `email_send`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailSendArgs {
    pub account: haruspex_services::email::auth::EmailAccount,
    pub message: haruspex_services::email::smtp_client::OutgoingMessage,
}

/// Arguments for `email_part_drop`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailPartDropArgs {
    pub ids: Vec<String>,
}

/// Arguments for `email_cancel`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct EmailCancelArgs {
    pub call_id: String,
}

/// Arguments for `dav_list_events`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DavListEventsArgs {
    pub accounts: Vec<crate::integrations::dav::account::DavAccount>,
    #[ts(optional = nullable)]
    pub start: Option<String>,
    #[ts(optional = nullable)]
    pub end: Option<String>,
    #[ts(optional = nullable)]
    pub calendar: Option<String>,
    #[ts(optional = nullable)]
    pub time_zone: Option<String>,
    #[ts(optional = nullable)]
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

/// Arguments for `dav_contact_addresses`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DavAccountsArgs {
    pub accounts: Vec<crate::integrations::dav::account::DavAccount>,
    #[ts(optional = nullable)]
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

/// Arguments for `weather_fetch`.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct WeatherFetchArgs {
    pub url: String,
    #[ts(optional = nullable)]
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

/// Arguments for `mcp_call_tool`. A browser's call answers no questions, so
/// there the last three are ignored.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct McpCallToolArgs {
    pub id: String,
    pub name: String,
    #[ts(type = "Record<string, unknown>")]
    pub arguments: serde_json::Value,
    #[ts(optional, type = "Record<string, unknown> | null")]
    pub input_responses: Option<serde_json::Value>,
    #[ts(optional = nullable)]
    pub request_state: Option<String>,
    #[ts(optional = nullable)]
    pub can_ask: Option<bool>,
}

/// Arguments for `code_git_status` and `code_git_branches`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct GitFolderArgs {
    pub folder: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `code_git_switch`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct GitSwitchArgs {
    pub folder: String,
    pub branch: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `code_git_create_branch`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct GitCreateBranchArgs {
    pub folder: String,
    pub branch: String,
    #[ts(optional = nullable)]
    pub from: Option<String>,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `code_git_worktree_remove`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct GitWorktreeArgs {
    pub path: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

/// Arguments for `email_forget_session`.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct AccountIdArgs {
    pub account_id: String,
}

/// Arguments for `dav_discover_collections` and `google_sign_out`. A browser's
/// `proxy` is ignored: the server uses Settings → Network's as stored.
// No Serialize: `ProxyConfig` has none, and only its TypeScript is needed.
#[derive(ts_rs::TS)]
#[ts(export, rename_all = "camelCase")]
#[allow(dead_code)]
pub struct DavAccountArgs {
    pub account: crate::integrations::dav::account::DavAccount,
    #[ts(optional = nullable)]
    pub proxy: Option<crate::proxy::ProxyConfig>,
}

typed_commands! {
    email_list_providers() -> Vec<haruspex_services::email::provider::EmailProviderPreset>;
    email_forget_session(AccountIdArgs) -> ();
    email_test_connection(EmailAccountArgs) -> ();
    email_test_smtp(EmailAccountArgs) -> ();
    email_mark_read(EmailMessageArgs) -> ();
    email_pictures(EmailPicturesArgs) -> HashMap<String, String>;
    email_trash(EmailMessageArgs) -> ();
    email_send(EmailSendArgs) -> haruspex_services::email::commands::SendOutcome;
    email_part_drop(EmailPartDropArgs) -> ();
    email_cancel(EmailCancelArgs) -> ();
    dav_list_events(DavListEventsArgs) -> haruspex_services::dav::commands::CalendarQueryResult;
    dav_contact_addresses(DavAccountsArgs) -> haruspex_services::dav::contact_book::ContactAddresses;
    weather_fetch(WeatherFetchArgs) -> String;
    mcp_call_tool(McpCallToolArgs) -> haruspex_services::mcp::types::McpCallOutcome;
    code_git_status(GitFolderArgs) -> Option<haruspex_services::code::git::GitStatus>;
    code_git_branches(GitFolderArgs) -> Vec<String>;
    code_git_switch(GitSwitchArgs) -> ();
    code_git_create_branch(GitCreateBranchArgs) -> ();
    code_git_worktree_remove(GitWorktreeArgs) -> haruspex_services::code::git::WorktreeRemoval;
    dav_discover_collections(DavAccountArgs) -> haruspex_services::dav::commands::DavCollections;
    google_sign_out(DavAccountArgs) -> ();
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
    generation_spend_get() -> GenerationSpend;
    audio_credit(AudioHashArgs) -> Option<haruspex_core::db::AudioCredit>;
    audio_score(AudioHashArgs) -> Option<String>;
    audio_job(AudioHashArgs) -> Option<haruspex_core::db::AudioJob>;
    command_sandbox_probe() -> SandboxProbe;
    command_sandbox_grant_toolchains() -> SandboxProbe;
    code_checkout_find(CheckoutFindArgs) -> Option<String>;
    generation_spend_record(GenerationSpendRecordArgs) -> GenerationSpend;
    generation_spend_adopt(GenerationSpendAdoptArgs) -> GenerationSpend;
    generation_spend_reset() -> GenerationSpend;
    db_list_conversations() -> Vec<ConversationSummary>;
    db_search_conversations(DbSearchConversationsArgs) -> Vec<String>;
    db_get_conversation(DbConversationIdArgs) -> ConversationWithMessages;
    db_create_conversation(DbConversationTitleArgs) -> ();
    db_save_message(DbSaveMessageArgs) -> f64;
    db_update_last_message_steps(DbUpdateLastMessageStepsArgs) -> ();
    db_rename_conversation(DbConversationTitleArgs) -> ();
    db_delete_conversation(DbConversationIdArgs) -> ();
    db_clear_all_conversations() -> ();
    db_replace_messages(DbReplaceMessagesArgs) -> ();
    db_truncate_messages(DbTruncateMessagesArgs) -> ();
    code_session_list() -> Vec<CodeSessionSummary>;
    code_project_create(CodeProjectCreateArgs) -> CodeProjectMade;
    deploy_target_get(DeploySessionArgs) -> Option<haruspex_core::db::DeployTarget>;
    deploy_templates() -> Vec<haruspex_services::app_toolchest::provision::DeployTemplate>;
    deploy_apps() -> haruspex_services::app_toolchest::apps::DeployApps;
    deploy_folder(DeployFolderArgs) -> haruspex_services::app_toolchest::existing::DeployFolder;
    deploy_repository_create(DeployFolderArgs) -> ();
    deploy_adopt(DeployAdoptArgs) -> DeployChanged;
    deploy_provision_start(DeployProvisionArgs) -> DeployProvisioned;
    deploy_provision_retry(DeployOperationArgs) -> DeployProvisioned;
    deploy_provision_cancel(DeployOperationArgs) -> ();
    deploy_state(DeploySessionArgs) -> Option<haruspex_services::app_toolchest::publish::DeployState>;
    deploy_publish(DeployPublishArgs) -> haruspex_services::app_toolchest::publish::DeployPublished;
    deploy_publish_cancel(DeployOperationArgs) -> ();
    deploy_changes(DeploySessionArgs) -> haruspex_services::app_toolchest::upload::DeployChanges;
    deploy_push(DeployPushArgs) -> haruspex_services::app_toolchest::upload::DeployPushed;
    deploy_reconnect(DeploySessionArgs) -> DeployChanged;
    deploy_target_forget(DeploySessionArgs) -> DeployChanged;
    code_session_create(CodeSessionCreateArgs) -> CodeSessionRow;
    code_session_load(CodeSessionIdArgs) -> CodeSessionRow;
    code_session_save(CodeSessionSaveArgs) -> CodeSessionSaved;
    code_session_set_root(CodeSessionSetRootArgs) -> CodeSessionRow;
    code_session_update_meta(CodeSessionUpdateMetaArgs) -> ();
    code_session_delete(CodeSessionIdArgs) -> ();
    code_session_fork(CodeSessionForkArgs) -> CodeSessionRow;
    code_checkpoint_before(CodeCheckpointPathsArgs) -> ();
    code_checkpoint_after(CodeCheckpointPathsArgs) -> ();
    code_checkpoint_plan(CodeCheckpointPlanArgs) -> Vec<RewindFile>;
    code_checkpoint_rewind(CodeCheckpointRewindArgs) -> RewindReport;
    code_bg_status(CodeBgStatusArgs) -> Vec<BgProcess>;
    code_bg_tail(CodeBgTailArgs) -> String;
    code_bg_stop(CodeBgStopArgs) -> ();
    code_bg_stop_owner(CodeBgStopOwnerArgs) -> u32;
    inference_complete(InferenceCompleteArgs) -> InferenceCompleteResponse;
    inference_stream_start(InferenceStreamStartArgs, onChunk: Channel<StreamChunk>) -> ();
    inference_stream_cancel(InferenceStreamCancelArgs) -> ();
    inference_resolve_descriptor(InferenceResolveDescriptorArgs) -> BackendDescriptor;
    jobs_run_now(JobsRunNowArgs) -> f64;
    jobs_cancel_run(JobsCancelRunArgs) -> bool;
    jobs_list_active() -> Vec<ActiveJobRun>;
    app_update_check() -> Option<AppUpdateOffer>;
    app_update_install(, onProgress: Channel<AppUpdateProgress>) -> ();
    app_update_package_manager() -> Option<String>;
    jobs_scheduler_sync() -> ();
    chat_send_turn(ChatSendTurnArgs) -> ChatTurnAck;
    chat_steer_turn(ChatSteerTurnArgs) -> bool;
    chat_cancel_turn(ChatConversationIdArgs) -> bool;
    chat_turn_running(ChatTurnRunningArgs) -> bool;
    chat_turns_active() -> Vec<ChatTurnAck>;
    chat_turn_live(ChatConversationIdArgs) -> Option<ChatTurnLive>;
    chat_compact(ChatConversationIdArgs) -> String;
    core_ephemeral_turn(CoreEphemeralTurnArgs) -> haruspex_core::chat::CoreEphemeralTurnResponse;
    core_ephemeral_cancel(CoreEphemeralCancelArgs) -> bool;
    notebook_chat_send(NotebookChatSendArgs) -> ChatTurnAck;
    core_external_tool_reply(CoreExternalToolReplyArgs) -> bool;
    core_external_tool_progress(CoreExternalToolProgressArgs) -> bool;
    core_interaction_reply(CoreInteractionReplyArgs) -> bool;
    browser_prompts_open() -> Vec<CoreEvent>;
    model_judge_reply(ModelJudgeReplyArgs) -> bool;
    core_run_python(CoreRunPythonArgs) -> PythonExecutionResult;
    core_reset_python(CoreResetPythonArgs) -> ();
    home_snapshot() -> HomeDashboardSnapshot;
    host_folder_list(HostFolderListArgs) -> HostFolderListing;
    host_folder_create(HostFolderCreateArgs) -> String;
    task_list(TaskListArgs) -> Vec<BackgroundTask>;
    task_cancel(TaskIdArgs) -> bool;
    shell_send_turn(ShellSendTurnArgs) -> ShellTurnAck;
    shell_steer_turn(ShellSteerTurnArgs) -> bool;
    shell_cancel_turn(ShellSessionIdArgs) -> bool;
    shell_turn_running(ShellTurnRunningArgs) -> bool;
    shell_turn_outcome(ShellSessionIdArgs) -> Option<ShellTurnOutcome>;
    code_send_turn(CodeSendTurnArgs) -> CodeTurnAck;
    code_steer_turn(CodeSteerTurnArgs) -> bool;
    code_cancel_turn(ShellSessionIdArgs) -> bool;
    code_turn_outcome(CodeTurnOutcomeArgs) -> Option<CodeTurnOutcome>;
    code_turn_live(ShellSessionIdArgs) -> Option<CodeTurnLive>;
    code_subtask_notice_take(CodeSubtaskNoticeTakeArgs) -> bool;
    code_notice_follow(CodeNoticeFollowArgs) -> ();
    code_cancel_subtask(CodeSubtaskIdArgs) -> bool;
    code_subtasks_live(CodeSubtaskIdsArgs) -> Vec<String>;
    image_rehydrate_local(ImageRehydrateLocalArgs) -> Vec<ImageRow>;
    skills_list(SkillsListArgs) -> Vec<SkillSummary>;
    skill_read(SkillReadArgs) -> SkillDoc;
    skills_shipped() -> Vec<ShippedSkill>;
    skill_restore_shipped(SkillRestoreArgs) -> ();
    skill_delete_user(SkillNameArgs) -> ();
    skills_user_dir() -> String;
    skills_project_root(SkillsProjectRootArgs) -> Option<String>;
    skills_project_info(SkillsProjectInfoArgs) -> ProjectInstructions;
    skills_agents_md(SkillsAgentsMdArgs) -> Option<AgentsMd>;
    folder_open(FolderOpenArgs) -> ();
    backup_inspect(BackupPathArgs) -> BackupSummary;
    backup_list(BackupPathArgs) -> Vec<BackupSummary>;
    backup_drive_sign_in(BackupDriveSignInArgs) -> DriveAccount;
    backup_drive_sign_in_cancel(BackupDriveSignInCancelArgs) -> ();
    backup_drive_probe(BackupDriveArgs) -> DriveProbe;
    backup_drive_list(BackupDriveArgs) -> Vec<BackupSummary>;
    backup_drive_restore_stage(BackupDriveRestoreStageArgs) -> ();
    backup_s3_probe(BackupS3Args) -> S3Probe;
    backup_s3_list(BackupS3Args) -> Vec<BackupSummary>;
    backup_s3_restore_stage(BackupS3RestoreStageArgs) -> ();
    backup_sftp_probe(BackupSftpProbeArgs) -> SftpProbe;
    backup_sftp_list(BackupSftpListArgs) -> Vec<BackupSummary>;
    backup_sftp_restore_stage(BackupSftpRestoreStageArgs) -> ();
    backup_restore_stage(BackupRestoreStageArgs) -> ();
    backup_restore_outcome() -> Option<BackupRestoreOutcome>;
    secret_get(SecretKeyArgs) -> Option<String>;
    image_engine_status() -> ImageEngineStatus;
    image_engine_stop() -> ();
    editor_check_files(EditorCheckFilesArgs) -> Vec<Option<String>>;
    models_wizard_mtp(ModelsWizardMtpArgs) -> bool;
    models_ram_offload_context(ModelsRamOffloadContextArgs) -> Option<u32>;
    image_normalize(ImageNormalizeArgs) -> NormalizeResult;
    image_default_profile() -> NormalizeProfile;
    image_check(ImageCheckArgs) -> CheckReport;
    image_contact_sheet(ImageContactSheetArgs) -> Vec<u8>;
    image_extract_palette(ImageExtractPaletteArgs) -> Vec<u32>;
    image_effective_profile(ImageEffectiveProfileArgs) -> NormalizeProfile;
    camera_position(CameraIdArgs) -> CameraPosition;
    camera_uvc_supported(CameraDeviceArgs) -> bool;
    camera_usb_devices(CameraOverridesArgs) -> UsbDevices;
    camera_onvif_discover() -> Vec<DiscoveredCamera>;
    camera_onvif_connect(CameraOnvifConnectArgs) -> OnvifConnection;
    camera_onvif_presets(CameraOnlyArgs) -> Vec<OnvifPreset>;
    camera_calibrate(CameraConfigArgs) -> PtzCalibration;
    camera_probe(CameraConfigArgs) -> CameraCaps;
    camera_snapshot(CameraSnapshotArgs) -> String;
    camera_listen(CameraListenArgs) -> CameraListenResult;
    camera_aim(CameraAimArgs) -> CameraAimResult;
    camera_reference_get(CameraIdArgs) -> References;
    camera_reference_set(CameraReferenceSetArgs) -> Light;
    camera_reference_clear(CameraReferenceClearArgs) -> ();
    camera_events_list(CameraEventsListArgs) -> Vec<CameraEvent>;
    camera_event_thumb(CameraEventIdArgs) -> String;
    camera_event_delete(CameraEventIdArgs) -> ();
    camera_event_dismiss(CameraEventDismissArgs) -> ();
    camera_events_clear(CameraEventsClearArgs) -> u32;
    camera_alert_send(CameraAlertSendArgs) -> String;
    camera_watch_status() -> CameraWatchStatus;
    code_pr_get(CodePrSessionArgs) -> Option<CodeSessionPr>;
    code_pr_link(CodePrLinkArgs) -> CodeSessionPr;
    code_pr_find(CodePrFindArgs) -> Option<CodeSessionPr>;
    code_pr_unlink(CodePrSessionArgs) -> ();
    code_pr_set_auto_merge(CodePrSwitchArgs) -> CodeSessionPr;
    code_pr_set_auto_fix(CodePrSwitchArgs) -> CodeSessionPr;
    code_pr_take_fix(CodePrTakeFixArgs) -> FixTake;
    code_pr_fix_ended(CodePrSessionArgs) -> ();
    code_pr_poll_now(CodePrSessionArgs) -> ();
    preview_frame(PreviewFrameArgs) -> ();
    preview_snapshot(PreviewSessionArgs) -> crate::preview::snapshot::PreviewShot;
    preview_console(PreviewSessionArgs) -> crate::preview::PreviewConsole;
    preview_act(PreviewActArgs) -> crate::preview::PreviewActed;
    open_url(OpenUrlArgs) -> ();
    notebook_file_store_path(NotebookFileStorePathArgs) -> haruspex_core::notebook_files::StoredFile;
    notebook_file_store_agent(NotebookFileStoreAgentArgs) -> haruspex_core::notebook_files::StoredFile;
    notebook_file_path(NotebookFileHashArgs) -> String;
    notebook_file_open(NotebookFileOpenArgs) -> ();
    notebook_file_from_image(NotebookFileHashArgs) -> haruspex_core::notebook_files::StoredFile;
    notebook_file_save_as(NotebookFileSaveAsArgs) -> ();
    get_server_status() -> haruspex_services::sidecar_util::SidecarStatus;
    get_cpu_fallback_state() -> Option<haruspex_services::server::GpuFallbackState>;
    start_server(StartServerArgs) -> ();
    stop_server() -> ();
    tts_initialize() -> ();
    recommended_context_size(RecommendedContextSizeArgs) -> u32;
    hardware_detect() -> haruspex_services::hardware::HardwareInfo;
    list_models() -> Vec<haruspex_core::models::ModelInfo>;
    get_active_model_path(ActiveModelPathArgs) -> Option<String>;
    cancel_download() -> ();
    import_model(ImportModelArgs) -> haruspex_core::models::ModelInfo;
    app_toolchest_probe(AppToolchestProbeArgs) -> haruspex_services::app_toolchest::detect::AppToolchestProbe;
    app_toolchest_status(AppToolchestStatusArgs) -> haruspex_services::app_toolchest::AppToolchestStatus;
    mcp_remote_sign_in(McpConfigProxyArgs) -> ();
    mcp_remote_sign_out(McpConfigProxyArgs) -> bool;
    mcp_connect_remote_server(McpConfigProxyArgs) -> ();
    mcp_start_server(McpConfigProxyArgs) -> ();
    mcp_probe_companion(McpProbeCompanionArgs) -> haruspex_services::mcp::companion::CompanionStatus;
    mcp_list_tools(McpListToolsArgs) -> Vec<haruspex_services::mcp::types::McpToolDescriptor>;
    mcp_question_next(McpQuestionNextArgs) -> haruspex_core::tools::mcp::elicit::McpQuestionStep;
    mcp_catalog() -> Vec<haruspex_services::mcp::catalog::CatalogEntry>;
    mcp_server_logs(McpIdArgs) -> Vec<String>;
    mcp_clear_server_logs(McpIdArgs) -> ();
    mcp_update_recover() -> Vec<String>;
    mcp_existing_dirs(McpExistingDirsArgs) -> Vec<String>;
    mcp_calls_in_flight(McpServerIdArgs) -> u32;
    mcp_update_rollback(McpServerIdArgs) -> ();
    mcp_update_commit(McpServerIdArgs) -> ();
    mcp_run_setup_command(McpRunSetupCommandArgs) -> String;
    mcp_install_addon(McpInstallAddonArgs) -> String;
    mcp_update_swap(McpUpdateSwapArgs) -> ();
    mcp_update_stage(McpUpdateStageArgs) -> ();
    shell_pending_command(PtySessionArgs) -> Option<String>;
    shell_platform_supported() -> bool;
    shell_get_context(PtySessionArgs) -> haruspex_services::shell::ShellContextResponse;
    shell_integration_hook(ShellIntegrationHookArgs) -> Option<String>;
    shell_write(ShellWriteArgs) -> ();
    shell_get_recent_commands(ShellRecentCommandsArgs) -> Vec<haruspex_services::shell::CapturedRegion>;
    shell_output_since(ShellOutputSinceArgs) -> String;
    code_write_overflow(CodeWriteOverflowArgs) -> String;
    fs_path_exists(FsWorkdirPathArgs) -> bool;
    fs_find_available_path(FsWorkdirPathArgs) -> String;
    fs_read_text_full(FsWorkdirPathArgs) -> String;
    fs_picture_base64(FsWorkdirPathArgs) -> String;
    fs_write_text(FsWriteTextArgs) -> ();
    fs_move_in_workdir(FsMoveArgs) -> ();
    fs_read_image(FsWorkdirPathArgs) -> String;
    fs_write_text_absolute(FsWriteTextAbsoluteArgs) -> ();
    fs_edit_text_absolute(FsEditTextAbsoluteArgs) -> haruspex_services::fs_tools::fuzzy::EditResult;
    fs_edit_text(FsEditTextArgs) -> haruspex_services::fs_tools::fuzzy::EditResult;
    fs_download_url(FsDownloadUrlArgs) -> String;
    voice_listen_start(VoiceListenStartArgs) -> u32;
    voice_listen_stop() -> ();
    voice_listen_hold(VoiceListenHoldArgs) -> ();
    pocket_tts_status() -> haruspex_services::pocket_tts::PocketStatus;
    pocket_tts_download(PocketTtsDownloadArgs) -> bool;
    pocket_tts_cloning_model_add(PocketTtsCloningModelAddArgs) -> ();
    pocket_tts_voice_copy(PocketTtsVoiceCopyArgs) -> ();
    voice_conversation_start(VoiceConversationStartArgs) -> u32;
    voice_conversation_stop() -> ();
    voice_conversation_say(VoiceConversationSayArgs) -> ();
    voice_conversation_hush() -> ();
    voice_conversation_resume() -> ();
    voice_conversation_hold(VoiceConversationHoldArgs) -> ();
    start_recording(VoiceDeviceArgs) -> ();
    stop_recording() -> crate::audio::Recording;
    speech_to_text_ready(SpeechToTextReadyArgs) -> Option<String>;
    speech_to_text_transcribe(SpeechToTextTranscribeArgs) -> haruspex_services::stt::Heard;
    whisper_video_model_path() -> Option<String>;
    whisper_video_model_download() -> String;
    voice_turn_model_path() -> Option<String>;
    voice_turn_model_download() -> String;
    get_app_logs() -> Vec<String>;
    get_server_logs() -> Vec<String>;
    get_tts_logs() -> Vec<String>;
    speech_to_text_logs() -> Vec<String>;
    whisper_video_logs() -> Vec<String>;
    image_engine_logs() -> Vec<String>;
    comfy_logs() -> Vec<String>;
    clear_app_logs() -> ();
    clear_server_logs() -> ();
    clear_tts_logs() -> ();
    speech_to_text_clear_logs() -> ();
    whisper_video_clear_logs() -> ();
    image_engine_clear_logs() -> ();
    comfy_clear_logs() -> ();
    get_search_stats() -> haruspex_services::proxy::CombinedSearchStats;
    reset_lifetime_search_stats() -> ();
    get_llama_crash_log() -> String;
    clear_llama_crash_log() -> ();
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
