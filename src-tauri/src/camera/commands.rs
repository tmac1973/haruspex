//! `haruspex_services::camera::commands`, with its Tauri commands.

pub use haruspex_services::camera::commands::*;

use super::aim::{self, Aim, CameraAimResult};
use super::alert_mail::CameraAlert;
use super::capture::{self};
use super::onvif::discovery::DiscoveredCamera;
use super::onvif::OnvifConnection;
use super::reference::{self, Light, References};
use super::usb::UsbDevices;
use super::watcher::{CameraWatchStatus, WatcherRegistry};
use super::{CameraCaps, CameraConfig, OnvifPreset};
use crate::db::{AlertLevel, CameraEvent, HourCounts, InstanceDb};
use crate::video::binaries::{resolve_tool, BinaryOverrides, Tool};
use haruspex_services::email::auth::EmailAccount;

/// One frame from the camera, as a `data:image/jpeg;base64,` URL.
#[tauri::command]
pub async fn camera_snapshot(
    config: CameraConfig,
    overrides: BinaryOverrides,
    max_width: Option<u32>,
) -> Result<String, String> {
    haruspex_services::camera::commands::camera_snapshot(config, overrides, max_width).await
}

/// Record `seconds` (at most 30) of the camera's sound and say how loud it
/// was; with `transcribe`, also what was said, through the video
/// whisper-server.
#[tauri::command]
pub async fn camera_listen(
    app: tauri::AppHandle,
    whisper: tauri::State<'_, crate::whisper::VideoWhisper>,
    models: tauri::State<'_, crate::models::ModelManager>,
    config: CameraConfig,
    seconds: u32,
    transcribe: bool,
    overrides: BinaryOverrides,
) -> Result<CameraListenResult, String> {
    reference::record_aim(&config.id, crate::time_util::now_ms());
    use crate::video::lease_whisper as lease_server;
    use crate::video::transcribe::{language_for, model_for};
    let ffmpeg = resolve_tool(Tool::Ffmpeg, &overrides).await?;
    // Found before recording, so a missing model doesn't waste the clip.
    let model = if transcribe {
        Some(
            model_for(models.models_dir())
                .ok_or("No speech model is installed. Settings → Audio downloads one.")?,
        )
    } else {
        None
    };
    let wav = capture::record_audio(&ffmpeg, &config, seconds).await?;
    let level_db = capture::level_db(&wav);
    let transcript = match model {
        Some(model) => {
            let _lease = lease_server(&app, &model).await?;
            let (segments, _) = whisper
                .0
                .transcribe_segments(wav, language_for(&model))
                .await?;
            let text: Vec<&str> = segments.iter().map(|s| s.text.trim()).collect();
            Some(text.join(" ").trim().to_string())
        }
        None => None,
    };
    Ok(CameraListenResult {
        transcript,
        level_db,
    })
}

/// What the camera's stream holds; the frontend saves it as the camera's `caps`.
#[tauri::command]
pub async fn camera_probe(
    config: CameraConfig,
    overrides: BinaryOverrides,
) -> Result<CameraCaps, String> {
    haruspex_services::camera::commands::camera_probe(config, overrides).await
}

/// The webcams and microphones plugged in, each webcam with its own mic when
/// one matches by name.
#[tauri::command]
pub async fn camera_usb_devices(overrides: BinaryOverrides) -> Result<UsbDevices, String> {
    haruspex_services::camera::commands::camera_usb_devices(overrides).await
}

/// The ONVIF cameras that answer on the local network within 3 seconds.
#[tauri::command]
pub async fn camera_onvif_discover() -> Result<Vec<DiscoveredCamera>, String> {
    haruspex_services::camera::commands::camera_onvif_discover().await
}

/// Sign in to the camera at `xaddr` (its ONVIF device service) and read its
/// streams, and its pan/tilt and presets if it has them.
#[tauri::command]
pub async fn camera_onvif_connect(
    xaddr: String,
    username: String,
    password: String,
) -> Result<OnvifConnection, String> {
    haruspex_services::camera::commands::camera_onvif_connect(xaddr, username, password).await
}

/// Read a saved camera's presets again, with its saved user name and password.
#[tauri::command]
pub async fn camera_onvif_presets(config: CameraConfig) -> Result<Vec<OnvifPreset>, String> {
    haruspex_services::camera::commands::camera_onvif_presets(config).await
}

/// Save where an ONVIF camera points now as a preset called `name`,
/// overwriting one of that name (ignoring case), then read its presets again.
#[tauri::command]
pub async fn camera_preset_save(
    config: CameraConfig,
    name: String,
) -> Result<CameraPresetSaved, String> {
    haruspex_services::camera::commands::camera_preset_save(config, name).await
}

/// Turn the camera, or send it to a preset, and wait for it to settle.
#[tauri::command]
pub async fn camera_aim(
    config: CameraConfig,
    aim: Aim,
    overrides: BinaryOverrides,
) -> Result<CameraAimResult, String> {
    haruspex_services::camera::commands::camera_aim(config, aim, overrides).await
}

/// Where a calibrated camera points, as far as Haruspex knows: Settings →
/// Cameras reads it on opening, so the edge buttons work before a turn.
#[tauri::command]
pub fn camera_position(camera_id: String) -> aim::CameraPosition {
    haruspex_services::camera::commands::camera_position(camera_id)
}

/// Measure how far a network camera's pan turns go (see `calibrate`). Takes
/// about a minute, and leaves the camera at home.
#[tauri::command]
pub async fn camera_calibrate(
    config: CameraConfig,
    overrides: BinaryOverrides,
) -> Result<super::PtzCalibration, String> {
    haruspex_services::camera::commands::camera_calibrate(config, overrides).await
}

/// Whether the USB webcam at `device` can pan or tilt over UVC. Always false
/// off Linux.
#[tauri::command]
pub async fn camera_uvc_supported(device: String) -> bool {
    haruspex_services::camera::commands::camera_uvc_supported(device).await
}

/// Take the cameras' watcher settings and how many days of events to keep:
/// delete older events, and start or stop watchers to match. The first call
/// starts the 30-second schedule.
#[tauri::command]
pub async fn camera_watch_set(
    app: tauri::AppHandle,
    registry: tauri::State<'_, WatcherRegistry>,
    configs: Vec<CameraConfig>,
    retention_days: u32,
    overrides: BinaryOverrides,
) -> Result<CameraWatchStatus, String> {
    let registry = registry.inner().clone();
    Ok(registry
        .set(
            &super::watcher_host(&app),
            configs,
            retention_days,
            overrides,
        )
        .await)
}

/// The cameras being watched, and what last went wrong for each.
#[tauri::command]
pub async fn camera_watch_status(
    registry: tauri::State<'_, WatcherRegistry>,
) -> Result<CameraWatchStatus, String> {
    haruspex_services::camera::commands::camera_watch_status(&registry).await
}

/// The newest events, of one camera or all, started within `since`..`until`
/// (epoch ms) if given; without thumbnails.
#[tauri::command]
pub async fn camera_events_list(
    db: tauri::State<'_, InstanceDb>,
    camera_id: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
    limit: u32,
) -> Result<Vec<CameraEvent>, String> {
    haruspex_services::camera::commands::camera_events_list(&db, camera_id, since, until, limit)
        .await
}

/// The newest events whose transcript or caption has every word of `query`.
#[tauri::command]
pub async fn camera_events_search(
    db: tauri::State<'_, InstanceDb>,
    query: String,
    camera_id: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
    limit: u32,
) -> Result<Vec<CameraEvent>, String> {
    haruspex_services::camera::commands::camera_events_search(
        &db, query, camera_id, since, until, limit,
    )
    .await
}

/// An event's thumbnail as a `data:image/jpeg;base64,` URL.
#[tauri::command]
pub async fn camera_event_thumb(
    db: tauri::State<'_, InstanceDb>,
    id: i64,
) -> Result<String, String> {
    haruspex_services::camera::commands::camera_event_thumb(&db, id).await
}

/// Save an event's caption, or mark it skipped with none.
#[tauri::command]
pub async fn camera_event_set_caption(
    db: tauri::State<'_, InstanceDb>,
    id: i64,
    caption: Option<String>,
) -> Result<(), String> {
    haruspex_services::camera::commands::camera_event_set_caption(&db, id, caption).await
}

/// Save an event's caption and its camera-alerts judgement together.
#[tauri::command]
pub async fn camera_event_set_judgement(
    db: tauri::State<'_, InstanceDb>,
    id: i64,
    caption: Option<String>,
    level: AlertLevel,
    reason: String,
) -> Result<(), String> {
    haruspex_services::camera::commands::camera_event_set_judgement(&db, id, caption, level, reason)
        .await
}

/// Mark an event's alert dismissed, with the user's note.
#[tauri::command]
pub async fn camera_event_dismiss(
    db: tauri::State<'_, InstanceDb>,
    id: i64,
    note: String,
) -> Result<(), String> {
    haruspex_services::camera::commands::camera_event_dismiss(&db, id, note).await
}

/// A camera's events per local hour since `since` (epoch ms), weekdays and
/// weekends apart; camera alerts learn its quiet hours from them.
#[tauri::command]
pub async fn camera_event_hour_counts(
    db: tauri::State<'_, InstanceDb>,
    camera_id: String,
    since: i64,
) -> Result<HourCounts, String> {
    haruspex_services::camera::commands::camera_event_hour_counts(&db, camera_id, since).await
}

/// Send a camera alert email from `account` to `to`, the addresses set in
/// Settings → Cameras → Alerts, with the pictures of `alert.event_ids`
/// attached. Its subject is fixed by its kind; nothing in it chooses who it
/// goes to. No copy goes to Sent. Returns the new Message-ID, for the next
/// alert to thread under.
#[tauri::command]
pub async fn camera_alert_send(
    db: tauri::State<'_, InstanceDb>,
    account: EmailAccount,
    to: Vec<String>,
    alert: CameraAlert,
) -> Result<String, String> {
    haruspex_services::camera::commands::camera_alert_send(&db, account, to, alert).await
}

/// Save a picture as a camera's room reference for its light (camera
/// alerts' This is normal); which light it was for.
#[tauri::command]
pub async fn camera_reference_set(
    app: tauri::AppHandle,
    camera_id: String,
    jpeg: String,
) -> Result<Light, String> {
    let dir = reference::refs_dir(&app_data(&app)?, &camera_id);
    let bytes = jpeg_from_data_url(&jpeg)?;
    tokio::task::spawn_blocking(move || reference::save(&dir, &bytes))
        .await
        .map_err(|e| e.to_string())?
}

/// A camera's day and night room references, with when each was saved.
#[tauri::command]
pub async fn camera_reference_get(
    app: tauri::AppHandle,
    camera_id: String,
) -> Result<References, String> {
    let dir = reference::refs_dir(&app_data(&app)?, &camera_id);
    tokio::task::spawn_blocking(move || {
        let one = |light| {
            reference::load(&dir, light).map(|(jpeg, set_at)| reference::Reference {
                set_at,
                data_url: data_url(&jpeg),
            })
        };
        References {
            day: one(Light::Day),
            night: one(Light::Night),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Remove a camera's reference for one light, or both when none is named.
#[tauri::command]
pub async fn camera_reference_clear(
    app: tauri::AppHandle,
    camera_id: String,
    light: Option<Light>,
) -> Result<(), String> {
    let dir = reference::refs_dir(&app_data(&app)?, &camera_id);
    match light {
        Some(l) => reference::clear(&dir, l),
        None => {
            reference::clear(&dir, Light::Day)?;
            reference::clear(&dir, Light::Night)
        }
    }
}

/// A room check's picture: the camera sent home first if it turns (unless
/// someone turned it in the last five minutes), then compared with its
/// reference. Its own turn home doesn't count as someone turning it.
#[tauri::command]
pub async fn camera_room_shot(
    app: tauri::AppHandle,
    config: CameraConfig,
    overrides: BinaryOverrides,
    last: Option<String>,
) -> Result<RoomShot, String> {
    let dir = reference::refs_dir(&app_data(&app)?, &config.id);
    let has_references = reference::load(&dir, Light::Day).is_some()
        || reference::load(&dir, Light::Night).is_some();
    let nothing = RoomShot {
        busy: true,
        jpeg: String::new(),
        night: false,
        similarity: None,
        reference_at: None,
        reference: None,
        has_references,
        similarity_to_last: None,
    };
    // No reference yet: nothing to compare with, so the camera isn't turned.
    if !has_references {
        return Ok(RoomShot {
            busy: false,
            ..nothing
        });
    }
    if config.ptz != super::PtzKind::None {
        if reference::busy(&config.id, crate::time_util::now_ms()) {
            return Ok(nothing);
        }
        let home = Aim::Move {
            direction: aim::AimDirection::Home,
            amount: Default::default(),
        };
        aim::aim(&config, &home, None).await?;
    }
    let ffmpeg = resolve_tool(Tool::Ffmpeg, &overrides).await?;
    let jpeg = capture::snapshot(&ffmpeg, &config, ROOM_SHOT_WIDTH).await?;
    let last = last.as_deref().map(jpeg_from_data_url).transpose()?;
    tokio::task::spawn_blocking(move || {
        let similarity_to_last = match &last {
            Some(l) => reference::similarity(l, &jpeg).ok(),
            None => None,
        };
        let night = reference::is_night(&jpeg)?;
        let light = if night { Light::Night } else { Light::Day };
        let (similarity, reference_at, reference) = match reference::load(&dir, light) {
            Some((r, at)) => (
                Some(reference::similarity(&r, &jpeg)?),
                Some(at),
                Some(data_url(&r)),
            ),
            None => (None, None, None),
        };
        Ok(RoomShot {
            busy: false,
            jpeg: data_url(&jpeg),
            night,
            similarity,
            reference_at,
            reference,
            has_references,
            similarity_to_last,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Log a room check that found the room changed: a `room` entry with its
/// picture and judgement already set. Returns the entry.
#[tauri::command]
pub async fn camera_room_event_add(
    app: tauri::AppHandle,
    db: tauri::State<'_, InstanceDb>,
    camera_id: String,
    jpeg: String,
    caption: String,
    level: AlertLevel,
    reason: String,
) -> Result<CameraEvent, String> {
    let events_dir = app_data(&app)?.join("camera_events");
    let bytes = jpeg_from_data_url(&jpeg)?;
    on_db(&db, move |db| {
        let now = crate::time_util::now_ms();
        let id = super::watcher::store_event(
            &db,
            &events_dir,
            &crate::db::NewCameraEvent {
                camera_id,
                started_at: now,
                ended_at: now,
                trigger: "room".into(),
                level_db: -120.0,
                transcript: String::new(),
            },
            Some(&bytes),
        )?;
        db.set_camera_event_judgement(id, Some(&caption), level, &reason)?;
        db.camera_event(id)?
            .ok_or_else(|| "The room entry was not saved.".to_string())
    })
    .await
}

/// The events waiting for a caption, oldest first.
#[tauri::command]
pub async fn camera_events_pending(
    db: tauri::State<'_, InstanceDb>,
    limit: u32,
) -> Result<Vec<CameraEvent>, String> {
    haruspex_services::camera::commands::camera_events_pending(&db, limit).await
}

/// Delete one event and its thumbnail.
#[tauri::command]
pub async fn camera_event_delete(db: tauri::State<'_, InstanceDb>, id: i64) -> Result<(), String> {
    haruspex_services::camera::commands::camera_event_delete(&db, id).await
}

/// Delete one camera's events, or every camera's, and their thumbnails; how
/// many were deleted.
#[tauri::command]
pub async fn camera_events_clear(
    db: tauri::State<'_, InstanceDb>,
    camera_id: Option<String>,
) -> Result<u32, String> {
    haruspex_services::camera::commands::camera_events_clear(&db, camera_id).await
}

fn app_data(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    app.path()
        .app_data_dir()
        .map_err(|e| format!("No app data folder: {e}"))
}
