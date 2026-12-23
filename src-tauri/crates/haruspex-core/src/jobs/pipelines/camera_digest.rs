//! Camera digest: summarise what the cameras' ambient logs recorded over a
//! period. Two stages.
//!
//! - Gather (no model): the chosen cameras set to Allow, and their log entries
//!   for the period. A camera set to Ask is skipped with a note; jobs never use
//!   one.
//! - Summarise: one model turn, given the entries as text, writes a summary
//!   and a few highlights. Its tools are `camera_log` (to look further) and,
//!   when the job asks for one and the model can see, `camera_snapshot`. Both
//!   pass through the camera gate, which refuses an Ask camera to a job.
//!
//! Entries camera alerts flagged Unusual or Urgent, and not dismissed, lead
//! the prompt and the result. With Email the result on, the summary goes to
//! the addresses in Settings → Cameras → Alerts.
//!
//! An empty period ends with "Nothing was logged." and no model turn, and no
//! email. The same pipeline as `src/lib/agent/jobs/types/camera-digest/`.

use std::collections::{HashMap, HashSet};

use chrono::{Local, TimeZone};
use serde_json::{json, Value};

use crate::camera::{
    self, camera_data_allowed, is_flagged, render_camera_log, stamp, Camera, NOT_LOCAL,
};
use crate::db::{CameraEvent, CameraEventFilter, StepStats};
use crate::jobs::pipelines::card_result::parse_model_json;
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
};
use crate::settings::{get_section_value, SettingsSection};
use crate::time_util::now_ms;
use crate::tools::native::email::configured_email_accounts;

/// Entries read from each camera's log, newest first, besides older flagged ones.
const PER_CAMERA: u32 = 200;
/// Flagged entries per camera that always reach the prompt.
const FLAGGED_PER_CAMERA: usize = 50;
const DAY: i64 = 24 * 3_600_000;
/// Tool rounds the summary turn may take: a few log searches and pictures.
const MAX_ITERATIONS: u32 = 8;
/// Pictures one alert email carries.
const MAX_ATTACHMENTS_PER_EMAIL: usize = 6;

const GATHER: i64 = 0;
const SUMMARISE: i64 = 1;

pub const NOTHING_LOGGED: &str = "Nothing was logged.";
pub const NO_VISION: &str = "Snapshot skipped: the model can't see images.";

const SYSTEM_PROMPT: &str = "You summarise what a person's home cameras logged. Each entry is one time something moved or someone spoke: what was said, and a one-line caption of what was seen. Some entries were flagged Unusual or Urgent, with why. Report only what the entries and pictures show; never guess who someone is. Answer with JSON only.";

pub fn plan_step_prompts() -> Vec<String> {
    vec!["Gather".into(), "Summarise".into()]
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Period {
    SinceLastRun,
    Last24h,
    Today,
}

/// The config stored on a job; anything missing or malformed takes its default.
struct Config {
    /// Camera ids; empty means every camera set to Allow.
    cameras: Vec<String>,
    period: Period,
    include_snapshot: bool,
    focus: String,
    email_result: bool,
}

fn parse_config(raw: &Value) -> Config {
    let flag = |key: &str| raw.get(key).and_then(Value::as_bool).unwrap_or(false);
    Config {
        cameras: raw
            .get("cameras")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(String::from))
            .collect(),
        period: match raw.get("period").and_then(Value::as_str) {
            Some("last_24h") => Period::Last24h,
            Some("today") => Period::Today,
            _ => Period::SinceLastRun,
        },
        include_snapshot: flag("include_snapshot"),
        focus: raw
            .get("focus")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        email_result: flag("email_result"),
    }
}

/// The cameras the job may read, and a note for each it can't: removed, or
/// set to Ask. No cameras chosen means every camera set to Allow.
fn resolve_digest_cameras(chosen: &[String], cameras: &[Camera]) -> (Vec<Camera>, Vec<String>) {
    if chosen.is_empty() {
        return (
            cameras.iter().filter(|c| c.allow).cloned().collect(),
            Vec::new(),
        );
    }
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for id in chosen {
        match cameras.iter().find(|c| &c.id == id) {
            None => notes
                .push("- A camera this job reads was removed in Settings → Cameras.".to_string()),
            Some(c) if !c.allow => notes.push(format!(
                "- Skipped {}: set to Ask (Settings → Cameras)",
                c.name
            )),
            Some(c) => out.push(c.clone()),
        }
    }
    (out, notes)
}

/// The period's start, as epoch ms.
fn period_start(period: Period, last_run: Option<i64>, now: i64) -> i64 {
    match (period, last_run) {
        (Period::Today, _) => Local
            .timestamp_millis_opt(now)
            .single()
            .and_then(|t| t.date_naive().and_hms_opt(0, 0, 0))
            .and_then(|t| Local.from_local_datetime(&t).earliest())
            .map_or(now - DAY, |t| t.timestamp_millis()),
        (Period::SinceLastRun, Some(last)) if last < now => last,
        _ => now - DAY,
    }
}

/// Split entries (newest first) into the flagged ones, up to
/// `FLAGGED_PER_CAMERA` a camera, and the rest.
fn split_flagged(events: &[CameraEvent]) -> (Vec<CameraEvent>, Vec<CameraEvent>) {
    let mut count: HashMap<&str, usize> = HashMap::new();
    let mut flagged = Vec::new();
    let mut rest = Vec::new();
    for e in events {
        let n = count.entry(e.camera_id.as_str()).or_insert(0);
        if is_flagged(e) && *n < FLAGGED_PER_CAMERA {
            *n += 1;
            flagged.push(e.clone());
        } else {
            rest.push(e.clone());
        }
    }
    (flagged, rest)
}

/// The entries the prompt can hold, oldest first: the newest that fit in
/// about half the context (four characters to a token), and how many older
/// ones were left out.
fn fit_entries(
    events: &[CameraEvent],
    cameras: &[Camera],
    context_size: u32,
    reserved: usize,
) -> (Vec<CameraEvent>, usize) {
    let budget = (context_size.max(2048) as usize * 2).saturating_sub(reserved);
    let mut used = 0;
    let mut kept = 0;
    for e in events {
        used += render_camera_log(std::slice::from_ref(e), cameras)
            .chars()
            .count()
            + 1;
        if used > budget {
            break;
        }
        kept += 1;
    }
    let mut fitted = events[..kept].to_vec();
    fitted.reverse();
    (fitted, events.len() - kept)
}

struct PromptParts<'a> {
    names: &'a str,
    since: i64,
    until: i64,
    log: &'a str,
    count: usize,
    omitted: usize,
    focus: &'a str,
    snapshot: bool,
    /// The flagged entries as log lines, oldest first; empty for none.
    flagged: &'a str,
}

fn summary_prompt(p: &PromptParts) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !p.flagged.is_empty() {
        lines.extend([
            "Flagged entries (Unusual or Urgent), oldest first:".to_string(),
            String::new(),
            p.flagged.to_string(),
            String::new(),
        ]);
    }
    lines.extend([
        format!(
            "Camera log for {}, from {} to {} (local time). {} {}, oldest first:",
            p.names,
            stamp(p.since),
            stamp(p.until),
            p.count,
            if p.count == 1 { "entry" } else { "entries" }
        ),
        String::new(),
        p.log.to_string(),
    ]);
    if p.omitted > 0 {
        lines.extend([
            String::new(),
            format!(
                "{} older entries were left out; camera_log can search them.",
                p.omitted
            ),
        ]);
    }
    if p.snapshot {
        lines.extend([
            String::new(),
            format!(
                "Take one picture from each of these cameras with camera_snapshot: {}.",
                p.names
            ),
        ]);
    }
    lines.push(String::new());
    if !p.focus.trim().is_empty() {
        lines.extend([format!("Focus: {}", p.focus.trim()), String::new()]);
    }
    lines.push(
        if p.flagged.is_empty() {
            "Summarise what happened in a short paragraph, then pick the moments worth knowing about."
        } else {
            "Start the summary with the flagged entries: what happened and why each was flagged. Then summarise the rest in a short paragraph, and pick the moments worth knowing about."
        }
        .to_string(),
    );
    lines.push("Reply with only a JSON object: {\"summary\":\"…\",\"flagged\":[{\"time\":\"03:10\",\"camera\":\"Kitchen\",\"text\":\"…\"}],\"highlights\":[{\"time\":\"14:03\",\"camera\":\"Kitchen\",\"text\":\"…\"}]}. \"flagged\" has one item per flagged entry, in time order, and is empty when none were flagged. At most 8 highlights, in time order; none if nothing stands out.".to_string());
    lines.join("\n")
}

fn read_highlights(
    value: Option<&Value>,
    key: &str,
    label: &str,
    max: usize,
) -> Result<Vec<Value>, String> {
    let list = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(format!("\"{key}\" must be an array.")),
    };
    list.iter()
        .take(max)
        .enumerate()
        .map(|(i, item)| {
            let mut out = serde_json::Map::new();
            for field in ["time", "camera", "text"] {
                let text = item
                    .get(field)
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("{label} {}'s \"{field}\" must be a string.", i + 1))?;
                out.insert(field.into(), json!(text));
            }
            Ok(Value::Object(out))
        })
        .collect()
}

/// Check the model's reply: `{ summary, highlights, flagged? }`, or a message
/// the model can act on.
fn parse_digest(text: &str) -> Result<Value, String> {
    let raw = parse_model_json(text)?;
    let summary = raw
        .get("summary")
        .and_then(Value::as_str)
        .ok_or("The reply must be an object with a \"summary\" string.")?;
    let highlights = read_highlights(raw.get("highlights"), "highlights", "Highlight", 8)?;
    let flagged = read_highlights(raw.get("flagged"), "flagged", "Flagged entry", 50)?;
    let mut digest = json!({ "summary": summary.trim(), "highlights": highlights });
    if !flagged.is_empty() {
        digest["flagged"] = Value::Array(flagged);
    }
    Ok(digest)
}

fn items<'a>(digest: &'a Value, key: &str) -> &'a [Value] {
    digest
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The digest as lines of text: the summary, flagged entries, then highlights.
fn digest_lines(digest: &Value) -> Vec<String> {
    let text = |item: &Value, key: &str| item[key].as_str().unwrap_or_default().to_string();
    let line = |h: &Value| {
        format!(
            "- {} · {} — {}",
            text(h, "time"),
            text(h, "camera"),
            text(h, "text")
        )
    };
    let flagged = items(digest, "flagged");
    let highlights = items(digest, "highlights");
    let mut lines = vec![text(digest, "summary")];
    if !flagged.is_empty() {
        lines.extend([String::new(), "Flagged:".to_string()]);
        lines.extend(flagged.iter().map(line));
    }
    if !highlights.is_empty() {
        if !flagged.is_empty() {
            lines.extend([String::new(), "Highlights:".to_string()]);
        }
        lines.extend(highlights.iter().map(line));
    }
    lines
}

struct Gathered {
    cameras: Vec<Camera>,
    /// Every camera in Settings, to name an entry's camera by.
    all: Vec<Camera>,
    notes: Vec<String>,
    since: i64,
    until: i64,
    /// Newest first.
    events: Vec<CameraEvent>,
}

/// The Gather stage: the cameras the job may read, and their entries for the period.
fn gather(ctx: &PipelineContext, config: &Config) -> Result<Gathered, String> {
    let db = &ctx.core.db;
    // The same model check the camera tools make on this job's turns.
    if !camera_data_allowed(
        ctx.descriptor.kind,
        &ctx.descriptor.base_url,
        &camera::trusted_servers(db),
    ) {
        return Err(NOT_LOCAL.into());
    }
    let all = camera::cameras(db);
    let (cameras, mut notes) = resolve_digest_cameras(&config.cameras, &all);
    if cameras.is_empty() {
        notes.push("No camera to read: set one to Allow in Settings → Cameras.".into());
        return Err(notes.join("\n"));
    }
    let until = now_ms();
    let last_run = if config.period == Period::SinceLastRun {
        ctx.scope
            .db
            .list_job_runs(ctx.job.id)
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.id != ctx.run_id && r.status == "succeeded")
            .map(|r| r.started_at.unwrap_or(r.queued_at))
    } else {
        None
    };
    let since = period_start(config.period, last_run, until);
    let mut events = Vec::new();
    for c in &cameras {
        let newest = |limit| CameraEventFilter {
            camera_id: Some(c.id.clone()),
            since: Some(since),
            until: Some(until),
            limit,
        };
        let mut read = db.list_camera_events(&newest(PER_CAMERA))?;
        // A flagged entry leads the digest however many came after it.
        let known: HashSet<i64> = read.iter().map(|e| e.id).collect();
        let flagged = db.list_flagged_camera_events(&newest(FLAGGED_PER_CAMERA as u32))?;
        read.extend(flagged.into_iter().filter(|e| !known.contains(&e.id)));
        notes.push(format!("- {}: {} entries", c.name, read.len()));
        events.extend(read);
    }
    events.sort_by_key(|e| std::cmp::Reverse((e.started_at, e.id)));
    Ok(Gathered {
        cameras,
        all,
        notes,
        since,
        until,
        events,
    })
}

/// The Summarise stage's model turn, asked once more when its reply doesn't parse.
async fn summarise(
    ctx: &PipelineContext,
    config: &Config,
    g: &Gathered,
) -> Result<(Value, StepStats), String> {
    let vision = ctx.descriptor.vision;
    let snapshot = config.include_snapshot && vision;
    let (mut flagged, rest) = split_flagged(&g.events);
    flagged.reverse();
    let flagged_text = render_camera_log(&flagged, &g.all);
    let (fitted, omitted) = fit_entries(
        &rest,
        &g.all,
        ctx.descriptor.context_size,
        flagged_text.chars().count(),
    );
    let names = g
        .cameras
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let prompt = summary_prompt(&PromptParts {
        names: &names,
        since: g.since,
        until: g.until,
        log: &render_camera_log(&fitted, &g.all),
        count: fitted.len(),
        omitted,
        focus: &config.focus,
        snapshot,
        flagged: &flagged_text,
    });
    let tools: &[&str] = if snapshot {
        &["camera_log", "camera_snapshot"]
    } else {
        &["camera_log"]
    };

    let mut message = prompt.clone();
    let mut spent: Option<StepStats> = None;
    loop {
        let started = now_ms();
        let mut spec = TurnSpec::new("summarise", SYSTEM_PROMPT, message);
        spec.max_iterations = MAX_ITERATIONS;
        spec.tools = TurnTools::Only(tools);
        let turn = ctx.run(spec).await?;
        let stats = step_stats_from_turn(&turn, now_ms() - started);
        let total = match &spent {
            Some(prev) => add_step_stats(prev, &stats),
            None => stats,
        };
        match parse_digest(&turn.final_answer) {
            Ok(digest) => return Ok((digest, total)),
            // The second reply failed too.
            Err(e) if spent.is_some() => return Err(e),
            Err(e) => {
                spent = Some(total);
                message = format!(
                    "{prompt}\n\nYour last reply could not be used: {e} Reply again with only the JSON object."
                );
            }
        }
    }
}

/// The account alerts go from, and where to; or why not.
fn alert_route(ctx: &PipelineContext) -> Result<(Value, Vec<String>), &'static str> {
    let db = &ctx.core.db;
    let alerts = get_section_value(db, SettingsSection::Cameras)
        .ok()
        .flatten()
        .and_then(|s| s.get("cameraAlerts").cloned())
        .unwrap_or(Value::Null);
    if alerts.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err("alerts are off (Settings → Cameras → Alerts)");
    }
    let to: Vec<String> = alerts
        .get("to")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(String::from))
        .collect();
    if to.is_empty() {
        return Err("no address to send to (Settings → Cameras → Alerts)");
    }
    let wanted = alerts.get("accountId").and_then(Value::as_str);
    let on = |a: &Value, key: &str| a.get(key).and_then(Value::as_bool) == Some(true);
    configured_email_accounts(&ctx.core.db, &ctx.scope.db, ctx.scope.user_id())
        .into_iter()
        .find(|a| {
            wanted.is_some()
                && a.get("id").and_then(Value::as_str) == wanted
                && on(a, "enabled")
                && on(a, "sendEnabled")
        })
        .map(|account| (account, to))
        .ok_or("the account can't send (Settings → Integrations → Email)")
}

/// Email the digest to the alert addresses, with the pictures of the first
/// flagged entries; why it wasn't sent, or `None` when it was.
async fn email_digest(ctx: &PipelineContext, digest: &Value, g: &Gathered) -> Option<String> {
    let (account, to) = match alert_route(ctx) {
        Ok(route) => route,
        Err(block) => return Some(format!("Email not sent: {block}")),
    };
    let (mut flagged, _) = split_flagged(&g.events);
    flagged.sort_by_key(|e| e.started_at);
    let ids: Vec<i64> = flagged
        .iter()
        .take(MAX_ATTACHMENTS_PER_EMAIL)
        .map(|e| e.id)
        .collect();
    let pictures: Vec<(String, String)> = ids
        .iter()
        .filter_map(|id| {
            let path = ctx.core.db.camera_event_thumb_path(*id).ok().flatten()?;
            Some((format!("event-{id}.jpg"), path))
        })
        .collect();
    let names = g
        .cameras
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut lines = vec![format!("Camera digest for {names}."), String::new()];
    lines.extend(digest_lines(digest));
    let alert = json!({ "kind": "digest", "lines": lines, "eventIds": ids });
    match ctx
        .core
        .email
        .camera_alert_send(account, to, alert, pictures)
        .await
    {
        Ok(_) => None,
        Err(e) if e.starts_with("Email not sent") => Some(e),
        Err(e) => Some(format!("Email not sent: {e}")),
    }
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let config = parse_config(&ctx.type_config());

    ctx.emit_progress("Reading the camera log");
    ctx.start_step(GATHER, "Gather");
    let gathered = gather(ctx, &config)?;
    ctx.finish_step(GATHER, &gathered.notes.join("\n"), None);

    ctx.start_step(SUMMARISE, "Summarise");
    if gathered.events.is_empty() {
        ctx.finish_step(SUMMARISE, NOTHING_LOGGED, None);
        return Ok(PipelineOutcome::with_result(
            json!({ "summary": NOTHING_LOGGED, "highlights": [] }),
        ));
    }
    ctx.emit_progress(format!(
        "Summarising {} camera log entries",
        gathered.events.len()
    ));
    let (digest, stats) = summarise(ctx, &config, &gathered).await?;
    let mut lines = digest_lines(&digest);
    if config.include_snapshot && !ctx.descriptor.vision {
        lines.extend([String::new(), NO_VISION.to_string()]);
    }
    if config.email_result {
        if let Some(failed) = email_digest(ctx, &digest, &gathered).await {
            lines.extend([String::new(), failed]);
        }
    }
    ctx.finish_step(SUMMARISE, &lines.join("\n"), Some(&stats));
    Ok(PipelineOutcome::with_result(digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::cameras_from;
    use crate::db::AlertLevel;

    fn cams() -> Vec<Camera> {
        cameras_from(&json!([
            { "id": "k", "name": "Kitchen", "permission": "allow" },
            { "id": "d", "name": "Front door", "permission": "ask" }
        ]))
    }

    fn event(id: i64, camera: &str, level: Option<AlertLevel>) -> CameraEvent {
        CameraEvent {
            id,
            camera_id: camera.into(),
            started_at: id * 1000,
            ended_at: id * 1000,
            trigger: "motion".into(),
            level_db: -120.0,
            transcript: String::new(),
            caption: Some("Someone walks past".into()),
            caption_status: "done".into(),
            has_thumb: false,
            alert_level: level,
            alert_reason: String::new(),
            dismissed_at: None,
            dismiss_note: String::new(),
        }
    }

    #[test]
    fn reads_the_allow_cameras_and_notes_the_rest() {
        let (all, notes) = resolve_digest_cameras(&[], &cams());
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "Kitchen");
        assert!(notes.is_empty());
        let chosen = ["d".to_string(), "gone".to_string(), "k".to_string()];
        let (some, notes) = resolve_digest_cameras(&chosen, &cams());
        assert_eq!(some.len(), 1);
        assert_eq!(
            notes,
            [
                "- Skipped Front door: set to Ask (Settings → Cameras)",
                "- A camera this job reads was removed in Settings → Cameras."
            ]
        );
    }

    #[test]
    fn starts_the_period_at_the_last_run_midnight_or_a_day_ago() {
        let now = Local
            .with_ymd_and_hms(2026, 11, 12, 15, 0, 0)
            .unwrap()
            .timestamp_millis();
        let midnight = now - 15 * 3_600_000;
        assert_eq!(period_start(Period::Today, None, now), midnight);
        assert_eq!(period_start(Period::Last24h, Some(now - 5), now), now - DAY);
        assert_eq!(
            period_start(Period::SinceLastRun, Some(now - 5), now),
            now - 5
        );
        // A first run, or a clock that went backwards, reads the last day.
        assert_eq!(period_start(Period::SinceLastRun, None, now), now - DAY);
        assert_eq!(
            period_start(Period::SinceLastRun, Some(now + 5), now),
            now - DAY
        );
    }

    #[test]
    fn leads_with_flagged_entries_and_leaves_dismissed_ones_with_the_rest() {
        let mut dismissed = event(3, "k", Some(AlertLevel::Urgent));
        dismissed.dismissed_at = Some(1);
        let events = vec![
            event(4, "k", Some(AlertLevel::Unusual)),
            dismissed,
            event(2, "k", Some(AlertLevel::Normal)),
            event(1, "k", None),
        ];
        let (flagged, rest) = split_flagged(&events);
        assert_eq!(flagged.iter().map(|e| e.id).collect::<Vec<_>>(), [4]);
        assert_eq!(rest.iter().map(|e| e.id).collect::<Vec<_>>(), [3, 2, 1]);

        // No more than 50 flagged entries a camera reach the prompt as flagged.
        let many: Vec<CameraEvent> = (0..60)
            .map(|i| event(100 - i, "k", Some(AlertLevel::Urgent)))
            .collect();
        let (flagged, rest) = split_flagged(&many);
        assert_eq!((flagged.len(), rest.len()), (FLAGGED_PER_CAMERA, 10));
    }

    #[test]
    fn keeps_the_newest_entries_that_fit_oldest_first() {
        let events: Vec<CameraEvent> = (0..200).map(|i| event(200 - i, "k", None)).collect();
        let (fitted, omitted) = fit_entries(&events, &cams(), 2048, 0);
        assert!(omitted > 0 && fitted.len() + omitted == 200);
        assert_eq!(fitted.last().unwrap().id, 200, "the newest is kept, last");
        assert!(fitted[0].id < fitted[1].id);
        let (all, none) = fit_entries(&events[..3], &cams(), 2048, 0);
        assert_eq!((all.len(), none), (3, 0));
    }

    #[test]
    fn checks_the_models_reply() {
        let digest = parse_digest(
            "```json\n{\"summary\":\" Quiet day. \",\"highlights\":[{\"time\":\"14:03\",\"camera\":\"Kitchen\",\"text\":\"A parcel came.\"}],\"flagged\":[]}\n```",
        )
        .unwrap();
        assert_eq!(
            digest,
            json!({ "summary": "Quiet day.", "highlights": [
                { "time": "14:03", "camera": "Kitchen", "text": "A parcel came." }
            ] })
        );
        assert_eq!(
            digest_lines(&digest),
            ["Quiet day.", "- 14:03 · Kitchen — A parcel came."]
        );
        assert_eq!(
            parse_digest("{\"highlights\":[]}").unwrap_err(),
            "The reply must be an object with a \"summary\" string."
        );
        assert_eq!(
            parse_digest("{\"summary\":\"x\",\"highlights\":{}}").unwrap_err(),
            "\"highlights\" must be an array."
        );
        assert_eq!(
            parse_digest("{\"summary\":\"x\",\"flagged\":[{\"time\":\"1\",\"camera\":2}]}")
                .unwrap_err(),
            "Flagged entry 1's \"camera\" must be a string."
        );
        let nine: Vec<Value> = (0..9)
            .map(|i| json!({ "time": i.to_string(), "camera": "K", "text": "t" }))
            .collect();
        let capped = parse_digest(&json!({ "summary": "s", "highlights": nine }).to_string());
        assert_eq!(items(&capped.unwrap(), "highlights").len(), 8);
    }

    #[test]
    fn writes_flagged_entries_before_the_highlights() {
        let digest = json!({
            "summary": "A busy night.",
            "flagged": [{ "time": "03:10", "camera": "Kitchen", "text": "Glass broke." }],
            "highlights": [{ "time": "14:03", "camera": "Kitchen", "text": "A parcel came." }]
        });
        assert_eq!(
            digest_lines(&digest),
            [
                "A busy night.",
                "",
                "Flagged:",
                "- 03:10 · Kitchen — Glass broke.",
                "",
                "Highlights:",
                "- 14:03 · Kitchen — A parcel came."
            ]
        );
    }

    #[test]
    fn asks_for_the_flagged_entries_first_and_a_picture_only_when_wanted() {
        let base = PromptParts {
            names: "Kitchen",
            since: 0,
            until: 1000,
            log: "LOG",
            count: 1,
            omitted: 0,
            focus: "",
            snapshot: false,
            flagged: "",
        };
        let plain = summary_prompt(&base);
        assert!(plain.starts_with("Camera log for Kitchen, from "));
        assert!(plain
            .contains("(local time). 1 entry, oldest first:\n\nLOG\n\nSummarise what happened"));
        assert!(!plain.contains("camera_snapshot") && !plain.contains("Focus:"));
        let full = summary_prompt(&PromptParts {
            count: 2,
            omitted: 7,
            focus: " the dog ",
            snapshot: true,
            flagged: "FLAGGED",
            ..base
        });
        assert!(full.starts_with(
            "Flagged entries (Unusual or Urgent), oldest first:\n\nFLAGGED\n\nCamera log for Kitchen"
        ));
        assert!(full.contains("2 entries, oldest first:"));
        assert!(full.contains("\n\n7 older entries were left out; camera_log can search them.\n\nTake one picture from each of these cameras with camera_snapshot: Kitchen.\n\nFocus: the dog\n\nStart the summary with the flagged entries"));
    }
}
