//! The arguments of the camera commands Settings → Cameras calls, one
//! struct each, named as the window sends them. The desktop app's commands
//! take them as separate parameters; a server (`haruspex-server`) reads them
//! from a browser's `/api/v1/rpc/{cmd}` body, and `rpc_manifest.rs` types
//! the window's `rpc.*` wrappers from them.

use serde::Deserialize;

use super::aim::Aim;
use super::alert_mail::CameraAlert;
use super::reference::Light;
use super::CameraConfig;
use crate::email::auth::EmailAccount;
use crate::video::binaries::BinaryOverrides;

/// One camera, by id.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraIdArgs {
    pub camera_id: String,
}

/// A webcam, by its device.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraDeviceArgs {
    pub device: String,
}

/// Settings → Video editing's ffmpeg, as the window has it.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraOverridesArgs {
    pub overrides: BinaryOverrides,
}

/// Sign in to a camera's ONVIF device service.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraOnvifConnectArgs {
    pub xaddr: String,
    pub username: String,
    pub password: String,
}

/// A camera, as Settings → Cameras has it.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraOnlyArgs {
    pub config: CameraConfig,
}

/// A camera, and the ffmpeg to reach it with.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraConfigArgs {
    pub config: CameraConfig,
    pub overrides: BinaryOverrides,
}

/// One frame, at most `max_width` wide.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraSnapshotArgs {
    pub config: CameraConfig,
    pub overrides: BinaryOverrides,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub max_width: Option<u32>,
}

/// A few seconds of the camera's sound.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraListenArgs {
    pub config: CameraConfig,
    pub seconds: u32,
    pub transcribe: bool,
    pub overrides: BinaryOverrides,
}

/// Turn a camera, or send it to a preset.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraAimArgs {
    pub config: CameraConfig,
    pub aim: Aim,
    pub overrides: BinaryOverrides,
}

/// A picture to keep as the camera's room reference.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraReferenceSetArgs {
    pub camera_id: String,
    /// A `data:image/jpeg;base64,` URL.
    pub jpeg: String,
}

/// A camera's reference for one light, or both with none.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraReferenceClearArgs {
    pub camera_id: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub light: Option<Light>,
}

/// The newest events, of one camera or all.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraEventsListArgs {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub camera_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable, type = "number | null")]
    pub since: Option<i64>,
    #[serde(default)]
    #[ts(optional = nullable, type = "number | null")]
    pub until: Option<i64>,
    pub limit: u32,
}

/// One logged event.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraEventIdArgs {
    #[ts(type = "number")]
    pub id: i64,
}

/// Dismiss an event's alert, with the user's note.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraEventDismissArgs {
    #[ts(type = "number")]
    pub id: i64,
    pub note: String,
}

/// Delete one camera's events, or every camera's.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CameraEventsClearArgs {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub camera_id: Option<String>,
}

/// A camera alert email, and who it goes to.
#[derive(Clone, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CameraAlertSendArgs {
    pub account: EmailAccount,
    pub to: Vec<String>,
    pub alert: CameraAlert,
}
