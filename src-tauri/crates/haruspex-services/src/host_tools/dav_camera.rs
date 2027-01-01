//! Headless Calendar (CalDAV), Contacts (CardDAV), and Camera execution for `HostToolBridge`.

use haruspex_core::settings::{get_section_value, SettingsSection};
use haruspex_core::tools::{ApprovalDecision, ApprovalRequest, ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use crate::camera::CameraConfig;
use crate::dav::account::DavAccount;

fn configured_dav_accounts(ctx: &ToolExecContext) -> Vec<DavAccount> {
    haruspex_core::tools::native::email::turn_accounts(ctx, "dav")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| serde_json::from_value::<DavAccount>(item).ok())
        .collect()
}

/// Settings → Network's proxy, which calendars and contacts go through.
fn dav_proxy(ctx: &ToolExecContext) -> Option<crate::proxy::ProxyConfig> {
    ctx.db.as_deref().and_then(crate::proxy::network_proxy)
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

pub use super::media::video_binary_overrides;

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
        ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat => Ok(()),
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
                match crate::dav::commands::dav_list_events(
                    accounts,
                    start,
                    end,
                    calendar,
                    tz,
                    dav_proxy(ctx),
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
                match crate::dav::commands::dav_search_events(
                    accounts,
                    query,
                    start,
                    end,
                    tz,
                    dav_proxy(ctx),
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
                match crate::dav::commands::dav_search_contacts(accounts, query, dav_proxy(ctx))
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
                match crate::dav::commands::dav_get_contact(accounts, id, dav_proxy(ctx)).await {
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
        "camera_snapshot" => {
            // The gate every camera tool passes: a camera by that name, and
            // its Ask / Allow permission. A job never gets an Ask camera.
            let name_arg = args.get("camera").and_then(Value::as_str).unwrap_or("");
            let allowed = match haruspex_core::tools::native::camera::camera_gate(
                ctx, name_arg, "look",
            )
            .await
            {
                Ok(camera) => camera,
                Err(answer) => return Some(answer),
            };
            let Some(cam) = configured_cameras(ctx)
                .into_iter()
                .find(|c| c.id == allowed.id)
            else {
                return Some(ToolOutput::err(format!(
                    "{}: its settings can't be read.",
                    allowed.name
                )));
            };
            let overrides = video_binary_overrides(ctx);
            let max_width = args
                .get("max_width")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            Some(
                match crate::camera::commands::camera_snapshot(cam.clone(), overrides, max_width)
                    .await
                {
                    Ok(data_url) => {
                        let when = haruspex_core::camera::stamp(haruspex_core::time_util::now_ms());
                        ToolOutput::with_picture(
                            format!(
                                "Took a picture from {} at {when}. You can now see it — describe or analyze it in your next response.",
                                cam.name
                            ),
                            format!("camera:{} {when}", cam.name),
                            data_url,
                        )
                    }
                    Err(e) => ToolOutput::err(format!("{}: {e}", cam.name)),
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
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::secrets::SecretRedactor;
    use std::sync::{Arc, Mutex};

    fn ctx(dir: &std::path::Path, integrations: Value) -> ToolExecContext {
        let db = haruspex_core::db::InstanceDb::open(&dir.join("t.db")).unwrap();
        haruspex_core::settings::put_section_value(
            &db,
            SettingsSection::Integrations,
            &integrations,
        )
        .unwrap();
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: haruspex_core::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            db: Some(Arc::new(db)),
            user_db: None,
            user_paths: None,
            bus: Default::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(haruspex_core::tools::NoopScreenCaptureService),
            interaction: Arc::new(haruspex_core::tools::HeadlessInteractionDelegate),
            external: None,
            cancel: Default::default(),
        }
    }

    #[tokio::test]
    async fn every_calendar_and_contact_tool_goes_through_the_network_proxy() {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen = asked.clone();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            seen.lock().unwrap().push(uri.to_string());
            async { axum::http::StatusCode::NOT_FOUND }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        // A host that only the proxy could reach.
        let ctx = ctx(
            dir.path(),
            json!({
                "integrations": { "dav": { "accounts": [{
                    "id": "a", "label": "Work", "enabled": true,
                    "address": "http://dav.invalid", "username": "u", "password": "test"
                }] } },
                "proxy": { "mode": "manual", "url": proxy, "bypass": "" }
            }),
        );
        for (tool, args) in [
            ("calendar_list_events", json!({})),
            ("calendar_search", json!({ "query": "x" })),
            ("contacts_search", json!({ "query": "x" })),
            ("contacts_get", json!({ "identifier": "x" })),
        ] {
            asked.lock().unwrap().clear();
            execute_dav_or_camera(tool, args, &ctx).await.unwrap();
            let asked = asked.lock().unwrap();
            assert!(
                asked.iter().any(|url| url.contains("dav.invalid")),
                "{tool}: {asked:?}"
            );
        }
    }
}
