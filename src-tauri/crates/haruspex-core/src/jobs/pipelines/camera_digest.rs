//! `camera_digest`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/camera-digest/` (#1541): the desktop window
//! runs this job type. Against the TypeScript pipeline it lacks the job's
//! period and focus, flagged and dismissed entries, the `camera_log` and
//! `camera_snapshot` tools, the stored `{ summary, highlights }` result the
//! Home card reads, and the email of the result.
//!
//! It keeps the two privacy rules: it reads only cameras set to Allow, and
//! only for the local model. (The TypeScript pipeline also lets a server
//! listed in Settings → Cameras see them; this one refuses every server.)
//! Then one tool-less turn summarises the last 24 hours of their log.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::db::CameraEventFilter;
use crate::inference::BackendKind;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;
use crate::settings::{get_section_value, SettingsSection};
use crate::time_util::now_ms;

/// Entries read from each camera's log, newest first.
const PER_CAMERA: u32 = 200;
const WINDOW_HOURS: i64 = 24;

/// The ids of the cameras the job may read: the ones it chose, or all of
/// them when it chose none, that are set to Allow in Settings → Cameras.
fn allowed_camera_ids(cameras: &Value, chosen: &[String]) -> Vec<String> {
    cameras
        .as_array()
        .map(|list| {
            list.iter()
                .filter(|c| c.get("permission").and_then(Value::as_str) == Some("allow"))
                .filter_map(|c| c.get("id").and_then(Value::as_str))
                .filter(|id| chosen.is_empty() || chosen.iter().any(|c| c == id))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    if ctx.descriptor.kind != BackendKind::Local {
        return Err("Camera logs are only shown to the local model.".into());
    }
    ctx.emit_progress("Reading the camera log");
    let cfg = ctx.type_config();
    let chosen: Vec<String> = cfg
        .get("cameras")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let settings =
        get_section_value(&ctx.core.db, SettingsSection::Cameras)?.unwrap_or(Value::Null);
    let camera_ids = allowed_camera_ids(settings.get("cameras").unwrap_or(&Value::Null), &chosen);
    if camera_ids.is_empty() {
        return Err("No camera to read: set one to Allow in Settings → Cameras.".into());
    }

    let window_hours = WINDOW_HOURS;
    let now = now_ms();
    let since = now - window_hours * 3_600_000;
    let mut events = Vec::new();
    for camera_id in &camera_ids {
        events.extend(ctx.core.db.list_camera_events(&CameraEventFilter {
            camera_id: Some(camera_id.clone()),
            since: Some(since),
            until: Some(now),
            limit: PER_CAMERA,
        })?);
    }
    events.sort_by_key(|e| std::cmp::Reverse((e.started_at, e.id)));

    if events.is_empty() {
        let msg = format!("No camera events recorded in the last {window_hours} hours.");
        return Ok(JobRunOutput {
            kind: "camera_digest".into(),
            title: ctx.job.name.clone(),
            summary: msg.clone(),
            markdown: format!("# {}\n\n{msg}\n", ctx.job.name),
            items: Vec::new(),
            notebook_id: None,
        });
    }

    let mut by_camera: BTreeMap<String, usize> = BTreeMap::new();
    let mut alert_count = 0usize;
    let mut lines = Vec::new();
    let mut items = Vec::new();

    for ev in &events {
        *by_camera.entry(ev.camera_id.clone()).or_insert(0) += 1;
        let is_alert = ev.alert_level.is_some();
        if is_alert {
            alert_count += 1;
        }
        let caption = ev
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("(uncaptioned)");
        let transcript = if ev.transcript.trim().is_empty() {
            String::new()
        } else {
            format!(" | audio: {}", ev.transcript.trim())
        };
        let alert_tag = ev
            .alert_level
            .as_ref()
            .map(|l| format!(" [ALERT: {l:?}]"))
            .unwrap_or_default();
        lines.push(format!(
            "- id={} camera={} started_at={} trigger={}{alert_tag}: {caption}{transcript}",
            ev.id, ev.camera_id, ev.started_at, ev.trigger
        ));
        if items.len() < 15 {
            items.push(JobOutputItem {
                title: format!("{}{alert_tag}", ev.camera_id),
                url: None,
                summary: format!("{caption}{transcript}"),
            });
        }
    }

    let counts_summary: Vec<String> = by_camera
        .iter()
        .map(|(cam, n)| format!("{cam}: {n}"))
        .collect();

    ctx.emit_progress(format!("Summarizing {} camera event(s)", events.len()));
    let system = "You are Haruspex running an unattended Camera Digest job. Summarize ONLY the real recorded events supplied below — never invent timestamps or activity. Group notable alerts first, then summarize routine patterns.";
    let user_prompt = format!(
        "Job: '{}'\nLookback: last {window_hours} hours\nTotal events: {} ({alert_count} alerts)\nPer camera: {}\n\nRecorded events:\n{}",
        ctx.job.name,
        events.len(),
        counts_summary.join(", "),
        lines.join("\n")
    );
    let answer = ctx.run_toolless_turn("camera", system, user_prompt).await?;

    let summary = format!(
        "{} camera event(s) in the last {window_hours}h ({alert_count} alert(s)).",
        events.len()
    );

    Ok(JobRunOutput {
        kind: "camera_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
