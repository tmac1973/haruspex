//! `camera_digest` unattended pipeline: queries real SQLite `camera_events`,
//! groups and filters by lookback window and camera, and summarizes actual
//! recorded motion/alert events without fabricating activity.

use std::collections::BTreeMap;

use crate::db::CameraEventFilter;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;
use crate::time_util::now_ms;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Reading recorded camera events from SQLite");
    let cfg = ctx.type_config();
    let window_hours = cfg
        .get("windowHours")
        .or_else(|| cfg.get("window_hours"))
        .and_then(|v| v.as_u64())
        .unwrap_or(24)
        .clamp(1, 720);
    let camera_id = cfg
        .get("cameraId")
        .or_else(|| cfg.get("camera_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let now = now_ms();
    let since = now - (window_hours as i64) * 3_600_000;
    let filter = CameraEventFilter {
        camera_id: camera_id.clone(),
        since: Some(since),
        until: Some(now),
        limit: 200,
    };
    let events = ctx.core.db.list_camera_events(&filter)?;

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
