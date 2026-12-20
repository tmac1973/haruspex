//! What core knows about the user's cameras without touching one: who may
//! use them, and the ambient log as text.
//!
//! - The gate every camera tool passes, in order: any cameras at all, a model
//!   allowed to see and hear them (the local model, or a server trusted in
//!   Settings → Cameras), a camera by that name, and the camera's Ask / Allow
//!   permission. A job never gets an Ask camera.
//! - The log's lines (`render_camera_log`) and the times a model gives
//!   (`parse_log_time`).
//!
//! Ported from `src/lib/agent/tools/_cameraGate.ts`, `src/lib/camera/trust.ts`
//! and `src/lib/camera/log.ts`.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use regex::Regex;
use serde_json::Value;

use crate::db::{AlertLevel, CameraEvent, InstanceDb};
use crate::inference::{is_openrouter_url, BackendDescriptor, BackendKind};
use crate::settings::{get_section_value, SettingsSection};

pub const NO_CAMERAS: &str = "No cameras are set up. Add one in Settings → Cameras.";
pub const NOT_LOCAL: &str =
    "Cameras only work with a model on this computer or a server trusted in Settings → Cameras.";
pub const ASK_IN_JOB: &str =
    "This camera is set to Ask, so jobs can't use it. Set it to Allow in Settings → Cameras.";
pub const CHAT_ONLY: &str = "Cameras work in Chat only.";

/// Entries `camera_log` returns unless asked for more or fewer.
pub const DEFAULT_LOG_LIMIT: u32 = 20;
/// The most it returns in one call.
pub const MAX_LOG_LIMIT: u32 = 100;

/// What the gate and the log need of a camera in Settings → Cameras.
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    pub id: String,
    pub name: String,
    /// The camera is set to Allow; otherwise Ask.
    pub allow: bool,
    /// Its ambient log is on.
    pub logging: bool,
}

/// Settings → Cameras, as stored.
fn section(db: &InstanceDb) -> Value {
    get_section_value(db, SettingsSection::Cameras)
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}

/// The cameras in Settings → Cameras, in their order.
pub fn cameras(db: &InstanceDb) -> Vec<Camera> {
    cameras_from(section(db).get("cameras").unwrap_or(&Value::Null))
}

pub fn cameras_from(list: &Value) -> Vec<Camera> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let id = c.get("id")?.as_str()?.to_string();
            let name = c.get("name").and_then(Value::as_str).unwrap_or(&id);
            Some(Camera {
                name: name.to_string(),
                allow: c.get("permission").and_then(Value::as_str) == Some("allow"),
                logging: c
                    .get("watcher")
                    .and_then(|w| w.get("enabled"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                id,
            })
        })
        .collect()
}

/// The servers marked as the user's own in Settings → Cameras.
pub fn trusted_servers(db: &InstanceDb) -> Vec<String> {
    section(db)
        .get("cameraTrustedServers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

// ── Which models may have camera frames and sound ────────────────────────

fn private_v4(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback() || ip.is_link_local()
}

fn private_v6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return private_v4(mapped);
    }
    let first = ip.segments()[0];
    // fc00::/7 (unique local) and fe80::/10 (link-local).
    (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
}

/// A server address as `cameraTrustedServers` stores and compares it.
fn server_key(url: &str) -> &str {
    url.trim().trim_end_matches('/')
}

/// Whether a server at `url` can be marked as the user's own: its host is
/// private, loopback or link-local, a `.local` / `.internal` name, or a name
/// with no dot, which only the local network's resolver can answer. A public
/// address or name never can, and OpenRouter never can.
pub fn is_trustable_server(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    if is_openrouter_url(url) {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Ipv4(ip)) => private_v4(ip),
        Some(url::Host::Ipv6(ip)) => private_v6(ip),
        Some(url::Host::Domain(host)) => {
            let host = host.to_lowercase();
            !host.is_empty()
                && (host == "localhost"
                    || host.ends_with(".localhost")
                    || host.ends_with(".local")
                    || host.ends_with(".internal")
                    || !host.contains('.'))
        }
        None => false,
    }
}

/// Whether camera frames and sound may go to the model at `base_url`:
/// always for the local model, never for OpenRouter or Anthropic, and for a remote server
/// only when it is in `trusted` and on the user's own network.
pub fn camera_data_allowed(kind: BackendKind, base_url: &str, trusted: &[String]) -> bool {
    match kind {
        BackendKind::Local => true,
        BackendKind::Openrouter | BackendKind::Anthropic => false,
        BackendKind::Remote => {
            let key = server_key(base_url);
            !key.is_empty()
                && is_trustable_server(key)
                && trusted.iter().any(|url| server_key(url) == key)
        }
    }
}

/// Why a turn on `descriptor` may not use the cameras at all, or `None`: there
/// are cameras, and this model may have their frames and sound.
pub fn camera_access_refusal(
    db: &InstanceDb,
    descriptor: &BackendDescriptor,
) -> Option<&'static str> {
    if cameras(db).is_empty() {
        return Some(NO_CAMERAS);
    }
    if !camera_data_allowed(descriptor.kind, &descriptor.base_url, &trusted_servers(db)) {
        return Some(NOT_LOCAL);
    }
    None
}

// ── Which camera ─────────────────────────────────────────────────────────

/// The camera the model named: by name, ignoring case and spaces at the ends,
/// or by id.
pub fn resolve_camera<'a>(name: &str, cameras: &'a [Camera]) -> Option<&'a Camera> {
    let wanted = name.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    cameras
        .iter()
        .find(|c| c.name.trim().to_lowercase() == wanted)
        .or_else(|| cameras.iter().find(|c| c.id == wanted))
}

/// The cameras' names, for a refusal that lists them.
pub fn camera_names(cameras: &[Camera]) -> String {
    cameras
        .iter()
        .map(|c| format!("\"{}\"", c.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the model is told when it named no camera, or one that isn't there.
pub fn no_such_camera(name: &str, cameras: &[Camera]) -> String {
    let asked = name.trim();
    let start = if asked.is_empty() {
        "Name a camera.".to_string()
    } else {
        format!("No camera is called \"{asked}\".")
    };
    format!("{start} The cameras are: {}.", camera_names(cameras))
}

/// What the model is told when the user said no to the prompt.
pub fn declined(camera: &str) -> String {
    format!("The user declined. Nothing was taken from {camera}; do not ask again unless they do.")
}

// ── The log as text ──────────────────────────────────────────────────────

fn local(ms: i64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Local::now)
}

/// Local date and time, to the second: "2026-11-12 14:03:22".
pub fn stamp(ms: i64) -> String {
    local(ms).format("%Y-%m-%d %H:%M:%S").to_string()
}

fn start_of_day(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .and_then(|t| Local.from_local_datetime(&t).earliest())
        .map_or(0, |t| t.timestamp_millis())
}

const HOUR: i64 = 3_600_000;

/// "last 3 hours", "past day" and the like, as epoch ms.
fn relative_time(text: &str, now: i64) -> Option<i64> {
    static LAST: OnceLock<Regex> = OnceLock::new();
    let found = LAST
        .get_or_init(|| {
            Regex::new(r"^(?:the\s+)?(?:last|past)\s+(?:(\d+(?:\.\d+)?)\s+)?(minute|hour|day)s?$")
                .expect("valid pattern")
        })
        .captures(text)?;
    let n: f64 = found
        .get(1)
        .map_or(Some(1.0), |m| m.as_str().parse().ok())?;
    let unit = match &found[2] {
        "minute" => 60_000,
        "hour" => HOUR,
        _ => 24 * HOUR,
    };
    Some(now - (n * unit as f64) as i64)
}

/// Whether a time is the earliest or the latest wanted.
#[derive(Clone, Copy, PartialEq)]
pub enum Edge {
    Since,
    Until,
}

/// A `since` or `until` the model gave, as epoch ms: an ISO time, "today",
/// "yesterday", "last hour" or "last N minutes / hours / days". `until` of a
/// day is that day's end. `Ok(None)` when none was given.
pub fn parse_log_time(raw: Option<&Value>, edge: Edge, now_ms: i64) -> Result<Option<i64>, String> {
    let given = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(other) => other.to_string(),
    };
    let text = given.to_lowercase();
    if text.is_empty() {
        return Ok(None);
    }
    let today = start_of_day(local(now_ms).date_naive());
    let since = edge == Edge::Since;
    match text.as_str() {
        "today" => return Ok(Some(if since { today } else { now_ms })),
        "yesterday" => {
            let start = start_of_day(local(today - 12 * HOUR).date_naive());
            return Ok(Some(if since { start } else { today - 1 }));
        }
        "now" => return Ok(Some(now_ms)),
        _ => {}
    }
    if let Some(ago) = relative_time(&text, now_ms) {
        return Ok(Some(ago));
    }
    // A bare date reads as local midnight; as `until` it is that day's end.
    if let Ok(day) = NaiveDate::parse_from_str(&given, "%Y-%m-%d") {
        let start = start_of_day(day);
        return Ok(Some(if since { start } else { start + 24 * HOUR - 1 }));
    }
    if let Ok(at) = DateTime::parse_from_rfc3339(&given) {
        return Ok(Some(at.timestamp_millis()));
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(at) = NaiveDateTime::parse_from_str(&given, format) {
            if let Some(at) = Local.from_local_datetime(&at).earliest() {
                return Ok(Some(at.timestamp_millis()));
            }
        }
    }
    let edge = if since { "since" } else { "until" };
    Err(format!(
        "Can't read {edge} \"{given}\". Use an ISO time (2026-11-12T14:00), \"today\", \"yesterday\" or \"last 3 hours\"."
    ))
}

/// The number of entries the model asked for, 1 to `MAX_LOG_LIMIT`.
pub fn log_limit(raw: Option<&Value>) -> u32 {
    let n = match raw {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    match n.filter(|n| n.is_finite()) {
        Some(n) => (n.round() as i64).clamp(1, i64::from(MAX_LOG_LIMIT)) as u32,
        None => DEFAULT_LOG_LIMIT,
    }
}

/// Text ending in a full stop, unless it already ends a sentence.
fn sentence(text: &str) -> String {
    let t = text.trim();
    if t.ends_with(['.', '!', '?', '…', '"', '\'', '”', ')']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

/// Whether camera alerts flagged an entry Unusual or Urgent.
fn alert_word(event: &CameraEvent) -> Option<&'static str> {
    match event.alert_level {
        Some(AlertLevel::Urgent) => Some("Urgent"),
        Some(AlertLevel::Unusual) => Some("Unusual"),
        _ => None,
    }
}

/// Whether camera alerts flagged an entry and it wasn't dismissed.
pub fn is_flagged(event: &CameraEvent) -> bool {
    alert_word(event).is_some() && event.dismissed_at.is_none()
}

/// One log entry as a line of text: local time, camera, trigger, the caption
/// (or why there is none), what was said, and an Unusual or Urgent judgement.
/// "2026-11-12 14:03:22 · Kitchen · motion — Seen: A man puts a box down. Heard: "Parcel for you.""
pub fn render_camera_log_entry(event: &CameraEvent, camera: &str) -> String {
    let seen = match (event.caption_status.as_str(), event.caption.as_deref()) {
        ("done", Some(caption)) if !caption.is_empty() => format!("Seen: {}", sentence(caption)),
        ("pending", _) => "Seen: caption pending.".to_string(),
        _ => "Seen: no caption.".to_string(),
    };
    let words = event.transcript.trim();
    let heard = if words.is_empty() {
        String::new()
    } else {
        format!(" Heard: \"{words}\"")
    };
    let trigger = match event.trigger.as_str() {
        "both" => "motion and sound",
        "room" => "room check",
        other => other,
    };
    let flagged = alert_word(event).map_or_else(String::new, |level| {
        let why = if event.alert_reason.is_empty() {
            ".".to_string()
        } else {
            format!(": {}", sentence(&event.alert_reason))
        };
        let dismissed = if event.dismissed_at.is_some() {
            " (dismissed)"
        } else {
            ""
        };
        format!(" {level}{why}{dismissed}")
    });
    format!(
        "{} · {camera} · {trigger} — {seen}{heard}{flagged}",
        stamp(event.started_at)
    )
}

/// Log entries, one per line, in the order given; camera ids named from
/// Settings → Cameras.
pub fn render_camera_log(events: &[CameraEvent], cameras: &[Camera]) -> String {
    events
        .iter()
        .map(|e| {
            let name = cameras
                .iter()
                .find(|c| c.id == e.camera_id)
                .map_or(e.camera_id.as_str(), |c| c.name.as_str());
            render_camera_log_entry(e, name)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(trigger: &str) -> CameraEvent {
        CameraEvent {
            id: 1,
            camera_id: "kitchen".into(),
            started_at: 0,
            ended_at: 0,
            trigger: trigger.into(),
            level_db: -120.0,
            transcript: String::new(),
            caption: None,
            caption_status: "skipped".into(),
            has_thumb: false,
            alert_level: None,
            alert_reason: String::new(),
            dismissed_at: None,
            dismiss_note: String::new(),
        }
    }

    #[test]
    fn only_a_server_on_the_users_own_network_can_be_trusted() {
        for url in [
            "http://192.168.1.20:8080/v1",
            "http://10.0.0.5",
            "http://172.16.4.1",
            "http://169.254.1.1",
            "http://127.0.0.1:1234",
            "http://localhost:8080",
            "http://compute:3000/v1",
            "http://box.local",
            "https://llm.lab.internal/v1",
            "http://[::1]:8080",
            "http://[fd12:3456::1]",
            "http://[fe80::1]",
            "http://[::ffff:192.168.1.1]",
        ] {
            assert!(is_trustable_server(url), "{url}");
        }
        for url in [
            "https://api.example.com/v1",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "https://openrouter.ai/api/v1",
            "http://[2001:db8::1]",
            "http://[::ffff:8.8.8.8]",
            "not a url",
            "",
        ] {
            assert!(!is_trustable_server(url), "{url}");
        }
    }

    #[test]
    fn camera_data_goes_to_the_local_model_or_a_trusted_server_only() {
        let trusted = vec!["http://compute:3000/v1/".to_string()];
        assert!(camera_data_allowed(BackendKind::Local, "", &[]));
        assert!(camera_data_allowed(
            BackendKind::Remote,
            "http://compute:3000/v1",
            &trusted
        ));
        // On the network, but not marked as the user's own.
        assert!(!camera_data_allowed(
            BackendKind::Remote,
            "http://other:3000/v1",
            &trusted
        ));
        // Marked, but not on the user's own network.
        assert!(!camera_data_allowed(
            BackendKind::Remote,
            "https://api.example.com/v1",
            &["https://api.example.com/v1".to_string()]
        ));
        assert!(!camera_data_allowed(
            BackendKind::Openrouter,
            "https://openrouter.ai/api/v1",
            &["https://openrouter.ai/api/v1".to_string()]
        ));
    }

    #[test]
    fn finds_a_camera_by_name_or_id() {
        let list = cameras_from(&json!([
            { "id": "cam-1", "name": "Kitchen", "permission": "allow", "watcher": { "enabled": true } },
            { "id": "cam-2", "name": "Front door", "permission": "ask" }
        ]));
        assert!(list[0].allow && list[0].logging);
        assert!(!list[1].allow && !list[1].logging);
        assert_eq!(resolve_camera("  kitchen ", &list).unwrap().id, "cam-1");
        assert_eq!(resolve_camera("cam-2", &list).unwrap().name, "Front door");
        assert!(resolve_camera("door", &list).is_none());
        assert_eq!(
            no_such_camera("Garage", &list),
            "No camera is called \"Garage\". The cameras are: \"Kitchen\", \"Front door\"."
        );
        assert_eq!(
            no_such_camera(" ", &list),
            "Name a camera. The cameras are: \"Kitchen\", \"Front door\"."
        );
    }

    #[test]
    fn writes_an_entry_as_one_line() {
        let at = Local
            .with_ymd_and_hms(2026, 11, 12, 14, 3, 22)
            .unwrap()
            .timestamp_millis();
        let mut e = event("motion");
        e.started_at = at;
        e.caption = Some("A man puts a box down".into());
        e.caption_status = "done".into();
        e.transcript = " Parcel for you. ".into();
        assert_eq!(
            render_camera_log_entry(&e, "Kitchen"),
            "2026-11-12 14:03:22 · Kitchen · motion — Seen: A man puts a box down. Heard: \"Parcel for you.\""
        );
        let mut pending = event("both");
        pending.started_at = at;
        pending.caption_status = "pending".into();
        pending.alert_level = Some(AlertLevel::Urgent);
        pending.alert_reason = "Glass broke".into();
        pending.dismissed_at = Some(1);
        assert_eq!(
            render_camera_log(&[pending.clone()], &[]),
            "2026-11-12 14:03:22 · kitchen · motion and sound — Seen: caption pending. Urgent: Glass broke. (dismissed)"
        );
        assert!(!is_flagged(&pending), "a dismissed entry is not flagged");
        pending.dismissed_at = None;
        assert!(is_flagged(&pending));
        let mut room = event("room");
        room.alert_level = Some(AlertLevel::Unusual);
        assert!(render_camera_log_entry(&room, "Hall")
            .ends_with("room check — Seen: no caption. Unusual."));
        room.alert_level = Some(AlertLevel::Normal);
        assert!(!is_flagged(&room));
    }

    #[test]
    fn reads_the_times_a_model_gives() {
        let at = |h, m, s| {
            Local
                .with_ymd_and_hms(2026, 11, 12, h, m, s)
                .unwrap()
                .timestamp_millis()
        };
        let now = at(15, 30, 0);
        let midnight = at(0, 0, 0);
        let parse = |text: &str, edge| parse_log_time(Some(&json!(text)), edge, now);
        assert_eq!(parse("today", Edge::Since), Ok(Some(midnight)));
        assert_eq!(parse("Today", Edge::Until), Ok(Some(now)));
        assert_eq!(
            parse("yesterday", Edge::Since),
            Ok(Some(midnight - 24 * HOUR))
        );
        assert_eq!(parse("yesterday", Edge::Until), Ok(Some(midnight - 1)));
        assert_eq!(parse("last 3 hours", Edge::Since), Ok(Some(now - 3 * HOUR)));
        assert_eq!(parse("past hour", Edge::Since), Ok(Some(now - HOUR)));
        assert_eq!(
            parse("the last 30 minutes", Edge::Since),
            Ok(Some(now - HOUR / 2))
        );
        assert_eq!(
            parse("2026-11-12T14:00", Edge::Since),
            Ok(Some(at(14, 0, 0)))
        );
        assert_eq!(parse("2026-11-12", Edge::Since), Ok(Some(midnight)));
        assert_eq!(
            parse("2026-11-12", Edge::Until),
            Ok(Some(midnight + 24 * HOUR - 1))
        );
        assert_eq!(parse("", Edge::Since), Ok(None));
        assert_eq!(parse_log_time(None, Edge::Since, now), Ok(None));
        assert_eq!(
            parse("teatime", Edge::Until).unwrap_err(),
            "Can't read until \"teatime\". Use an ISO time (2026-11-12T14:00), \"today\", \"yesterday\" or \"last 3 hours\"."
        );
    }

    #[test]
    fn keeps_the_number_of_entries_in_range() {
        assert_eq!(log_limit(None), DEFAULT_LOG_LIMIT);
        assert_eq!(log_limit(Some(&json!(""))), DEFAULT_LOG_LIMIT);
        assert_eq!(log_limit(Some(&json!("many"))), DEFAULT_LOG_LIMIT);
        assert_eq!(log_limit(Some(&json!(0))), 1);
        assert_eq!(log_limit(Some(&json!("7"))), 7);
        assert_eq!(log_limit(Some(&json!(2.6))), 3);
        assert_eq!(log_limit(Some(&json!(5000))), MAX_LOG_LIMIT);
    }
}
