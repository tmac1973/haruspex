//! Typed settings sections and key partitioning for the unified `app_settings`
//! SQLite table.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};

/// Monotonic settings schema version stored on every `app_settings` row.
pub const CURRENT_SCHEMA_VERSION: i64 = 1;

/// All domain and operational sections persisted in `app_settings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSection {
    Inference,
    Ui,
    Integrations,
    Media,
    Cameras,
    Remote,
    Code,
    Shell,
    Background,
    OwnerClients,
    OwnerTls,
    InstanceIdentity,
    CreatedFiles,
}

impl SettingsSection {
    /// The 8 user-facing frontend/shared sections exposed via `settings_load_all`
    /// and cleared by `settings_reset_defaults`.
    pub const FRONTEND_SECTIONS: &'static [SettingsSection] = &[
        SettingsSection::Inference,
        SettingsSection::Ui,
        SettingsSection::Integrations,
        SettingsSection::Media,
        SettingsSection::Cameras,
        SettingsSection::Remote,
        SettingsSection::Code,
        SettingsSection::Shell,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            SettingsSection::Inference => "inference",
            SettingsSection::Ui => "ui",
            SettingsSection::Integrations => "integrations",
            SettingsSection::Media => "media",
            SettingsSection::Cameras => "cameras",
            SettingsSection::Remote => "remote",
            SettingsSection::Code => "code",
            SettingsSection::Shell => "shell",
            SettingsSection::Background => "background",
            SettingsSection::OwnerClients => "owner_clients",
            SettingsSection::OwnerTls => "owner_tls",
            SettingsSection::InstanceIdentity => "instance_identity",
            SettingsSection::CreatedFiles => "created_files",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "inference" => Some(Self::Inference),
            "ui" => Some(Self::Ui),
            "integrations" => Some(Self::Integrations),
            "media" => Some(Self::Media),
            "cameras" => Some(Self::Cameras),
            "remote" => Some(Self::Remote),
            "code" => Some(Self::Code),
            "shell" => Some(Self::Shell),
            "background" => Some(Self::Background),
            "owner_clients" => Some(Self::OwnerClients),
            "owner_tls" => Some(Self::OwnerTls),
            "instance_identity" => Some(Self::InstanceIdentity),
            "created_files" => Some(Self::CreatedFiles),
            _ => None,
        }
    }

    pub const fn is_frontend(self) -> bool {
        matches!(
            self,
            Self::Inference
                | Self::Ui
                | Self::Integrations
                | Self::Media
                | Self::Cameras
                | Self::Remote
                | Self::Code
                | Self::Shell
        )
    }
}

/// All frontend-visible settings sections loaded from SQLite at app startup.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    #[ts(type = "number")]
    pub schema_version: i64,
    #[ts(type = "Record<string, Record<string, unknown>>")]
    pub sections: BTreeMap<String, Value>,
}

/// Rust-only operational section: `background` (replaces `background.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundPrefs {
    #[serde(default)]
    pub tray: bool,
}

/// Rust-only operational section: `instance_identity` (replaces `instance-id`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct InstanceIdentityRecord {
    pub id: String,
}

/// Rust-only operational section: `created_files` (replaces `created_files.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedFilesRecord {
    #[serde(default)]
    pub scopes: HashMap<String, HashMap<String, String>>,
}

/// Rust-only operational section: `owner_tls` (replaces `owner-tls.json`).
///
/// Stored as base64-encoded raw bytes so both Unix UTF-8 JSON and Windows
/// DPAPI-wrapped blobs round-trip identically without weakening key protection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerTlsStored {
    pub raw_base64: String,
}

/// Map a top-level `AppSettings` key to its owning domain section.
///
/// Every key in `AppSettings` has an explicit home; unknown keys from future
/// builds fall back to `SettingsSection::Ui` so they are never silently dropped.
pub fn section_for_app_key(key: &str) -> SettingsSection {
    match key {
        // Inference & model parameters
        "contextSize"
        | "allowSpillToSystemRam"
        | "visionProjectorInSystemRam"
        | "localParallelSlots"
        | "kvCacheQuant"
        | "llamaServerExtraArgs"
        | "maxResponseTokens"
        | "maxResponseTokensFileWrite"
        | "maxResponseTokensFileWriteDefaulted"
        | "keepRecentToolResults"
        | "activeLocalModelFilename"
        | "thinkingEnabled"
        | "mtpEnabled"
        | "reasoningEffort"
        | "reasoningEffortDefaulted"
        | "customSystemPrompt"
        | "inferenceBackend" => SettingsSection::Inference,

        // Integrations, search, proxy, API keys, memory
        "searchProvider"
        | "braveApiKey"
        | "braveApiKeySaved"
        | "searxngUrl"
        | "browserPath"
        | "searchRecency"
        | "apiKeys"
        | "integrations"
        | "proxy"
        | "searchProxy"
        | "memoryEnabled"
        | "memoryConfirmWrites"
        | "sandboxEnabled"
        | "sandboxApproval"
        | "sandboxTimeoutSeconds"
        | "sandboxNetAccess" => SettingsSection::Integrations,

        // Media: speech/TTS, music, images, video generation & editing
        "ttsVoice"
        | "ttsReadTablesByColumn"
        | "speechBackendKind"
        | "speechServerBaseUrl"
        | "speechServerApiKeyId"
        | "speechServerModelId"
        | "audioOutputDevice"
        | "audioInputDevice"
        | "speechModel"
        | "musicBackendKind"
        | "musicToolchestBaseUrl"
        | "musicToolchestApiKeyId"
        | "musicToolchestModelId"
        | "musicAceBaseUrl"
        | "musicAceModel"
        | "musicDefaultDurationSec"
        | "generationServers"
        | "imageModels"
        | "videoModels"
        | "imageUpscalers"
        | "videoUpscalers"
        | "upscalersSeeded"
        | "videoEditingEnabled"
        | "videoFfmpegChoice"
        | "videoMeltChoice"
        | "videoFfmpegPath"
        | "videoFfprobePath"
        | "videoMeltPath"
        | "videoPreset"
        | "videoEditor"
        | "videoIntroPath"
        | "videoOutroPath"
        | "videoEncoder" => SettingsSection::Media,

        // Cameras
        "cameras" | "cameraTrustedServers" | "cameraEventRetentionDays" | "cameraAlerts" => {
            SettingsSection::Cameras
        }

        // Remote access, owner API, peers
        "remoteAccessEnabled"
        | "remoteAccessPort"
        | "remoteAccessToken"
        | "remoteAccessTokenSaved"
        | "remoteAccessMode"
        | "remoteAccessTrustedHosts"
        | "remoteAccessLinkHost"
        | "ownerApiEnabled"
        | "ownerApiPort"
        | "ownerApiBindAll"
        | "ownerApiLinkBase"
        | "ownerApiAccess"
        | "ownerApiTrustedHosts"
        | "ownerApiTrustedSettings"
        | "ownerApiAllowShell"
        | "peersEnabled"
        | "peers"
        | "refusedPeers" => SettingsSection::Remote,

        // Code tab & skills
        "codeCustomSystemPrompt"
        | "skills"
        | "codeAutoApprove"
        | "codePrFixTries"
        | "codeRunCommandTimeoutSecs"
        | "codeCommandExec"
        | "commandMemoryLimitPercent"
        | "codeHelpers"
        | "codeHelperConfig"
        | "codeMaxIterations"
        | "codeMaxIterationsEnabled"
        | "codeBgLogCapMb"
        | "codeSubtasks"
        | "codeSubtaskMaxRounds"
        | "codeStorePowershell"
        | "codeLastRoot"
        | "codeLastWslDistro"
        | "codeNewWorktree"
        | "codeSidebarWidth"
        | "codeSidebarOpen" => SettingsSection::Code,

        // Shell tab
        "shellBinary"
        | "shellSelection"
        | "shellHistoryTurnsForPrompt"
        | "shellIncludeHistoryFile"
        | "shellMaxBytesPerCapture"
        | "shellSidebarWidth"
        | "shellFullAccessDefault"
        | "shellMaxIterations"
        | "shellMaxIterationsEnabled" => SettingsSection::Shell,

        // UI, chat, jobs, notebooks, general preferences (+ unknown fallback)
        _ => SettingsSection::Ui,
    }
}

/// True when `key` controls host-local security, trust, remote-shell access,
/// sandbox policy, or local executable paths and therefore MUST NOT be modified
/// over the remote HTTP API (Desktop-only).
pub fn is_desktop_only_setting_key(key: &str) -> bool {
    if key.starts_with("ownerApi") || key.starts_with("remoteAccess") {
        return true;
    }
    if key.ends_with("BinaryPath") || key.ends_with("ExecutablePath") {
        return true;
    }
    matches!(
        key,
        "peersEnabled"
            | "peers"
            | "refusedPeers"
            | "sandboxEnabled"
            | "sandboxApproval"
            | "sandboxNetAccess"
            | "sandboxTimeoutSeconds"
            | "browserPath"
            | "videoFfmpegPath"
            | "videoFfprobePath"
            | "videoMeltPath"
            | "videoFfmpegChoice"
            | "videoMeltChoice"
            | "llamaServerExtraArgs"
            | "codeAutoApprove"
            | "codeCommandExec"
            | "shellBinary"
            | "shellSelection"
            | "shellFullAccessDefault"
            | "uvPath"
            | "pythonPath"
            | "ruffPath"
    )
}

/// Partition a flat `0.2.x` `haruspex-settings` JSON object into per-section
/// JSON objects.
pub fn partition_legacy_app_settings(
    flat: &Map<String, Value>,
) -> BTreeMap<SettingsSection, Map<String, Value>> {
    let mut out: BTreeMap<SettingsSection, Map<String, Value>> = BTreeMap::new();
    for (k, v) in flat {
        let section = section_for_app_key(k);
        out.entry(section).or_default().insert(k.clone(), v.clone());
    }
    out
}

impl Ord for SettingsSection {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl PartialOrd for SettingsSection {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
