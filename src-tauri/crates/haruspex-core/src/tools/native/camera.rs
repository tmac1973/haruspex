//! `camera_log`: the ambient log the watchers keep (Settings → Cameras → Edit
//! → Log motion and speech), searched by camera, words and time. The model
//! gets what was heard and the caption of what was seen as text, never the
//! pictures.
//!
//! The same tool as `src/lib/agent/tools/camera-log.ts`, behind the same gate
//! (`camera_gate`, which the app's `camera_snapshot` passes too). With no
//! camera named it reads every camera the turn may: Allow cameras, plus the
//! Ask ones once the user says yes to a single prompt naming them all. A job
//! gets the Allow cameras only. Whether the turn's model may have camera data
//! at all is checked before any camera tool runs (`agent::iteration`).

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::camera::{
    self, declined, log_limit, no_such_camera, parse_log_time, render_camera_log, resolve_camera,
    Camera, Edge, ASK_IN_JOB, CHAT_ONLY, DEFAULT_LOG_LIMIT, MAX_LOG_LIMIT, NO_CAMERAS,
};
use crate::db::{CameraEvent, CameraEventFilter, InstanceDb};
use crate::time_util::now_ms;
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::registry::{NativeTool, ToolExecContext, ToolMeta, ToolModeProfile};
use crate::tools::ToolDefinition;

/// Ask the user whether this turn may use `cameras` to `action`.
async fn ask(ctx: &ToolExecContext, cameras: &[&Camera], action: &str) -> bool {
    let names: Vec<&str> = cameras.iter().map(|c| c.name.as_str()).collect();
    let request = ApprovalRequest {
        session_id: ctx.session_id.clone(),
        kind: "camera".into(),
        title: format!("Camera access: {}", names.join(", ")),
        detail: format!("Allow {action} on {}", names.join(", ")),
        payload: json!({ "cameras": names, "action": action }),
    };
    matches!(
        ctx.interaction
            .request_approval(request, ctx.cancel.clone())
            .await,
        Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat)
    )
}

/// The checks that need no camera name: there are cameras, and the turn is a
/// Chat turn or a job's.
fn access(ctx: &ToolExecContext) -> Result<(&InstanceDb, Vec<Camera>), ToolOutput> {
    let db = ctx
        .db
        .as_deref()
        .ok_or_else(|| ToolOutput::err(NO_CAMERAS))?;
    let all = camera::cameras(db);
    if all.is_empty() {
        return Err(ToolOutput::err(NO_CAMERAS));
    }
    if matches!(ctx.profile, ToolModeProfile::Code | ToolModeProfile::Shell) {
        return Err(ToolOutput::err(CHAT_ONLY));
    }
    Ok((db, all))
}

/// Whether someone is there to answer a prompt: a Chat turn, never a job.
fn interactive(ctx: &ToolExecContext) -> bool {
    ctx.profile == ToolModeProfile::Chat
}

/// Run every check for using camera `name` to `action`. With someone there
/// and the camera on Ask, this asks and waits. `Err` is what to answer the
/// model with: a refusal, or that the user declined.
pub async fn camera_gate(
    ctx: &ToolExecContext,
    name: &str,
    action: &str,
) -> Result<Camera, ToolOutput> {
    let (_, all) = access(ctx)?;
    let Some(found) = resolve_camera(name, &all) else {
        return Err(ToolOutput::err(no_such_camera(name, &all)));
    };
    if found.allow {
        return Ok(found.clone());
    }
    if !interactive(ctx) {
        return Err(ToolOutput::err(ASK_IN_JOB));
    }
    if ask(ctx, &[found], action).await {
        Ok(found.clone())
    } else {
        // A no is an answer, not an error.
        Err(ToolOutput::ok(declined(&found.name)))
    }
}

/// The cameras whose log this call may read when the model named none, and a
/// note on any left out.
async fn log_cameras(ctx: &ToolExecContext) -> Result<(Vec<Camera>, String), ToolOutput> {
    let (_, all) = access(ctx)?;
    let (allowed, asking): (Vec<Camera>, Vec<Camera>) = all.iter().cloned().partition(|c| c.allow);
    if asking.is_empty() {
        return Ok((allowed, String::new()));
    }
    let left = format!(
        "Left out {}",
        asking
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if !interactive(ctx) {
        if allowed.is_empty() {
            return Err(ToolOutput::err(ASK_IN_JOB));
        }
        return Ok((
            allowed,
            format!("{left}: set to Ask, so jobs can't read them."),
        ));
    }
    if ask(ctx, &asking.iter().collect::<Vec<_>>(), "read_log").await {
        return Ok((all, String::new()));
    }
    if allowed.is_empty() {
        return Err(ToolOutput::ok(
            "The user declined. No camera log was read; do not ask again unless they do.",
        ));
    }
    Ok((allowed, format!("{left}: the user declined.")))
}

/// The cameras' entries, newest first.
fn read_log(
    db: &InstanceDb,
    cameras: &[Camera],
    query: &str,
    since: Option<i64>,
    until: Option<i64>,
    limit: u32,
) -> Result<Vec<CameraEvent>, String> {
    let mut events = Vec::new();
    for c in cameras {
        let filter = CameraEventFilter {
            camera_id: Some(c.id.clone()),
            since,
            until,
            limit,
        };
        events.extend(if query.is_empty() {
            db.list_camera_events(&filter)?
        } else {
            db.search_camera_events(query, &filter)?
        });
    }
    events.sort_by_key(|e| std::cmp::Reverse((e.started_at, e.id)));
    events.truncate(limit as usize);
    Ok(events)
}

pub struct CameraLogTool;

#[async_trait]
impl NativeTool for CameraLogTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "camera_log",
            "Search the log the user's cameras keep while their ambient log is on: one entry per time something moved or someone spoke, with what was said and a one-line description of what was seen. Newest first; no pictures. Use it for questions about the past, like whether anyone came by today.",
            json!({
                "type": "object",
                "properties": {
                    "camera": {
                        "type": "string",
                        "description": "One camera's name, as camera_list gives it. Leave out for every camera."
                    },
                    "query": {
                        "type": "string",
                        "description": "Words to look for in what was said or seen (every word must match). Leave out for every entry."
                    },
                    "since": {
                        "type": "string",
                        "description": "Earliest time: an ISO time (2026-11-12T14:00), \"today\", \"yesterday\" or \"last 3 hours\"."
                    },
                    "until": {
                        "type": "string",
                        "description": "Latest time, in the same forms as since."
                    },
                    "limit": {
                        "type": "integer",
                        "description": format!("How many entries, 1 to {MAX_LOG_LIMIT}. Defaults to {DEFAULT_LOG_LIMIT}.")
                    }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "camera_log".into(),
            family: "camera".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let now = now_ms();
        let since = match parse_log_time(args.get("since"), Edge::Since, now) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(e),
        };
        let until = match parse_log_time(args.get("until"), Edge::Until, now) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(e),
        };
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = match args.get("camera") {
            Some(Value::String(s)) => s.trim().to_string(),
            None | Some(Value::Null) => String::new(),
            Some(other) => other.to_string(),
        };
        let named = !name.is_empty();

        let picked = if named {
            camera_gate(ctx, &name, "read_log")
                .await
                .map(|c| (vec![c], String::new()))
        } else {
            log_cameras(ctx).await
        };
        let (cameras, note) = match picked {
            Ok(p) => p,
            Err(answer) => return answer,
        };
        let Some(db) = ctx.db.as_deref() else {
            return ToolOutput::err(NO_CAMERAS);
        };
        let events = match read_log(
            db,
            &cameras,
            query,
            since,
            until,
            log_limit(args.get("limit")),
        ) {
            Ok(events) => events,
            Err(e) => return ToolOutput::err(format!("Reading the camera log failed: {e}")),
        };
        let tail = if note.is_empty() {
            String::new()
        } else {
            format!("\n{note}")
        };
        if events.is_empty() {
            let place = if named {
                format!("{}'s log", cameras[0].name)
            } else {
                "the camera log".to_string()
            };
            let matching = if query.is_empty() {
                String::new()
            } else {
                format!(" matching \"{query}\"")
            };
            let off = if cameras.iter().all(|c| !c.logging) {
                " The ambient log is off; Settings → Cameras turns it on."
            } else {
                ""
            };
            return ToolOutput::ok(format!(
                "No entries in {place}{matching} for that time.{off}{tail}"
            ));
        }
        // Every camera's name, so an entry is named even when its camera was left out.
        let all = camera::cameras(db);
        ToolOutput::ok(format!(
            "{} {}, newest first (local time):\n{}{tail}",
            events.len(),
            if events.len() == 1 {
                "entry"
            } else {
                "entries"
            },
            render_camera_log(&events, &all)
        ))
    }
}
