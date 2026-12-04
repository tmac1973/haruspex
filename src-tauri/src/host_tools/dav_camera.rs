//! Headless Calendar (CalDAV), Contacts (CardDAV), and Camera execution for `HostToolBridge`.

use haruspex_core::settings::{get_section_value, SettingsSection};
use haruspex_core::tools::{ApprovalDecision, ApprovalRequest, ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use crate::camera::CameraConfig;
use crate::integrations::dav::account::DavAccount;
use crate::video::binaries::BinaryOverrides;

fn configured_dav_accounts(ctx: &ToolExecContext) -> Vec<DavAccount> {
    let Some(db) = ctx.db.as_ref() else {
        return Vec::new();
    };
    let val = get_section_value(db, SettingsSection::Integrations)
        .ok()
        .flatten();
    let arr = val
        .as_ref()
        .and_then(|v| {
            v.get("integrations")
                .and_then(|i| i.get("dav"))
                .or_else(|| v.get("dav"))
                .and_then(|d| d.get("accounts"))
                .and_then(|a| a.as_array())
        })
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| serde_json::from_value::<DavAccount>(item).ok())
        .collect()
}

fn configured_cameras(ctx: &ToolExecContext) -> Vec<CameraConfig> {
    let Some(db) = ctx.db.as_ref() else {
        return Vec::new();
    };
    let val = get_section_value(db, SettingsSection::Cameras)
        .ok()
        .flatten();
    let arr = val
        .as_ref()
        .and_then(|v| {
            v.get("cameras")
                .and_then(|c| c.as_array())
                .or_else(|| v.get("cameraList").and_then(|c| c.as_array()))
        })
        .cloned()
        .unwrap_or_default();
    arr.into_iter()
        .filter_map(|item| serde_json::from_value::<CameraConfig>(item).ok())
        .collect()
}

pub fn video_binary_overrides(ctx: &ToolExecContext) -> BinaryOverrides {
    let Some(db) = ctx.db.as_ref() else {
        return BinaryOverrides::default();
    };
    let val = get_section_value(db, SettingsSection::Media).ok().flatten();
    let get = |k: &str| {
        val.as_ref()
            .and_then(|v| v.get(k))
            .and_then(|s| s.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    BinaryOverrides {
        ffmpeg: get("videoFfmpegPath"),
        ffprobe: get("videoFfprobePath"),
        melt: get("videoMeltPath"),
        ..Default::default()
    }
}

fn pick_camera<'a>(
    cameras: &'a [CameraConfig],
    hint: Option<&str>,
) -> Result<&'a CameraConfig, String> {
    if cameras.is_empty() {
        return Err("No cameras configured in Settings → Cameras.".into());
    }
    if let Some(h) = hint.map(str::trim).filter(|s| !s.is_empty()) {
        let low = h.to_ascii_lowercase();
        if let Some(found) = cameras
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(h) || c.name.to_ascii_lowercase().contains(&low))
        {
            return Ok(found);
        }
        return Err(format!("Camera '{h}' not found."));
    }
    Ok(&cameras[0])
}

async fn approve_camera(
    ctx: &ToolExecContext,
    camera_name: &str,
    action: &str,
) -> Result<(), String> {
    let decision = ctx
        .interaction
        .request_approval(
            ApprovalRequest {
                session_id: ctx.session_id.clone(),
                kind: "camera".into(),
                title: format!("Camera access: {camera_name}"),
                detail: format!("Allow {action} on camera '{camera_name}'"),
                payload: json!({
                    "cameras": [camera_name],
                    "action": action,
                }),
            },
            ctx.cancel.clone(),
        )
        .await?;
    match decision {
        ApprovalDecision::Approved => Ok(()),
        ApprovalDecision::Denied { reason } => Err(format!(
            "Camera access denied ({})",
            reason.unwrap_or_else(|| "denied".into())
        )),
        ApprovalDecision::TimedOut => Err("Camera access approval timed out".into()),
    }
}

pub async fn execute_dav_or_camera(
    name: &str,
    args: Value,
    ctx: &ToolExecContext,
) -> Option<ToolOutput> {
    match name {
        "calendar_list_events" => {
            let accounts = configured_dav_accounts(ctx);
            if accounts.is_empty() {
                return Some(ToolOutput::err(
                    "No calendar accounts configured in Settings → Integrations → Calendar.",
                ));
            }
            let start = args.get("start").and_then(Value::as_str).map(String::from);
            let end = args.get("end").and_then(Value::as_str).map(String::from);
            let calendar = args
                .get("calendar")
                .and_then(Value::as_str)
                .map(String::from);
            let tz = args
                .get("time_zone")
                .and_then(Value::as_str)
                .map(String::from);
            Some(
                match crate::integrations::dav::commands::dav_list_events(
                    accounts, start, end, calendar, tz, None,
                )
                .await
                {
                    Ok(res) => ToolOutput::ok(
                        serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "calendar_search" => {
            let accounts = configured_dav_accounts(ctx);
            if accounts.is_empty() {
                return Some(ToolOutput::err(
                    "No calendar accounts configured in Settings → Integrations → Calendar.",
                ));
            }
            let Some(query) = args.get("query").and_then(Value::as_str).map(String::from) else {
                return Some(ToolOutput::err("Error: missing required argument 'query'"));
            };
            let start = args.get("start").and_then(Value::as_str).map(String::from);
            let end = args.get("end").and_then(Value::as_str).map(String::from);
            let tz = args
                .get("time_zone")
                .and_then(Value::as_str)
                .map(String::from);
            Some(
                match crate::integrations::dav::commands::dav_search_events(
                    accounts, query, start, end, tz, None,
                )
                .await
                {
                    Ok(res) => ToolOutput::ok(
                        serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "contacts_search" => {
            let accounts = configured_dav_accounts(ctx);
            if accounts.is_empty() {
                return Some(ToolOutput::err(
                    "No contact accounts configured in Settings → Integrations.",
                ));
            }
            let Some(query) = args.get("query").and_then(Value::as_str).map(String::from) else {
                return Some(ToolOutput::err("Error: missing required argument 'query'"));
            };
            Some(
                match crate::integrations::dav::commands::dav_search_contacts(accounts, query, None)
                    .await
                {
                    Ok(res) => ToolOutput::ok(
                        serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "contacts_get" => {
            let accounts = configured_dav_accounts(ctx);
            if accounts.is_empty() {
                return Some(ToolOutput::err(
                    "No contact accounts configured in Settings → Integrations.",
                ));
            }
            let Some(id) = args
                .get("identifier")
                .and_then(Value::as_str)
                .map(String::from)
            else {
                return Some(ToolOutput::err(
                    "Error: missing required argument 'identifier'",
                ));
            };
            Some(
                match crate::integrations::dav::commands::dav_get_contact(accounts, id, None).await
                {
                    Ok(res) => ToolOutput::ok(
                        serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "camera_list" => {
            let cams = configured_cameras(ctx);
            let summary: Vec<Value> = cams
                .iter()
                .map(|c| json!({ "id": c.id, "name": c.name }))
                .collect();
            Some(ToolOutput::ok(
                serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "[]".into()),
            ))
        }
        "camera_snapshot" | "camera_look" | "camera_look_around" => {
            let cams = configured_cameras(ctx);
            let cam = match pick_camera(&cams, args.get("camera").and_then(Value::as_str)) {
                Ok(c) => c.clone(),
                Err(e) => return Some(ToolOutput::err(e)),
            };
            if let Err(e) = approve_camera(ctx, &cam.name, name).await {
                return Some(ToolOutput::err(e));
            }
            let overrides = video_binary_overrides(ctx);
            let max_width = args
                .get("max_width")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            Some(
                match crate::camera::commands::camera_snapshot(cam.clone(), overrides, max_width)
                    .await
                {
                    Ok(data_url) => ToolOutput {
                        content: format!("Captured snapshot from camera '{}'.", cam.name),
                        is_error: false,
                        images: vec![data_url],
                        fetched_image_urls: Vec::new(),
                        is_blocked_web_read: false,
                    },
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "camera_save_preset" => {
            let cams = configured_cameras(ctx);
            let cam = match pick_camera(&cams, args.get("camera").and_then(Value::as_str)) {
                Ok(c) => c.clone(),
                Err(e) => return Some(ToolOutput::err(e)),
            };
            let Some(preset_name) = args.get("name").and_then(Value::as_str).map(String::from)
            else {
                return Some(ToolOutput::err("Error: missing required argument 'name'"));
            };
            if let Err(e) = approve_camera(ctx, &cam.name, "save_preset").await {
                return Some(ToolOutput::err(e));
            }
            Some(
                match crate::camera::commands::camera_preset_save(cam, preset_name).await {
                    Ok(saved) => ToolOutput::ok(
                        serde_json::to_string_pretty(&saved).unwrap_or_else(|_| "{}".into()),
                    ),
                    Err(e) => ToolOutput::err(e),
                },
            )
        }
        "camera_log" => {
            let Some(db) = ctx.db.as_ref() else {
                return Some(ToolOutput::err("Database unavailable"));
            };
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let camera_id = args.get("camera").and_then(Value::as_str).map(String::from);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as u32;
            let filter = haruspex_core::db::CameraEventFilter {
                camera_id,
                since: None,
                until: None,
                limit,
            };
            let res = if !query.trim().is_empty() {
                db.search_camera_events(query, &filter)
            } else {
                db.list_camera_events(&filter)
            };
            Some(match res {
                Ok(events) => ToolOutput::ok(
                    serde_json::to_string_pretty(&events).unwrap_or_else(|_| "[]".into()),
                ),
                Err(e) => ToolOutput::err(e),
            })
        }
        _ => None,
    }
}
