//! `haruspex-server audit`: who did what to this server, and from where
//! (core's `db::audit`). It reads while the server runs. The one-off
//! commands that change the server write a row of their own here too.

use std::path::Path;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use haruspex_core::db::{AuditActor, AuditEntry, AuditOutcome, AuditQuery, NewAuditEntry};
use haruspex_services::db::InstanceDb;

use crate::backup::DATABASE;

/// `--since`: `30m`, `24h`, `7d` back from now, or a date or time
/// (`2026-12-01`, `2026-12-01 14:00`, RFC 3339), local unless it says.
/// Unix milliseconds.
pub fn parse_since(text: &str, now: DateTime<Utc>) -> Result<i64, String> {
    let t = text.trim();
    let bad = || {
        format!("--since {t}: give an age (30m, 24h, 7d) or a time (2026-12-01, 2026-12-01 14:00)")
    };
    if let Some((n, unit)) = t
        .char_indices()
        .last()
        .map(|(i, c)| (&t[..i], c.to_ascii_lowercase()))
    {
        if let Ok(n) = n.parse::<i64>() {
            let secs = match unit {
                's' => n,
                'm' => n * 60,
                'h' => n * 3600,
                'd' => n * 86_400,
                'w' => n * 7 * 86_400,
                _ => return Err(bad()),
            };
            return Ok(now.timestamp_millis() - secs * 1000);
        }
    }
    if let Ok(at) = DateTime::parse_from_rfc3339(t) {
        return Ok(at.timestamp_millis());
    }
    let local = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(t, f).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(t, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
    })
    .ok_or_else(bad)?;
    Local
        .from_local_datetime(&local)
        .earliest()
        .map(|at| at.timestamp_millis())
        .ok_or_else(bad)
}

/// The rows `q` finds, oldest first, one a line, or as JSON.
pub fn list(data: &Path, q: &AuditQuery, json: bool) -> Result<String, String> {
    let path = data.join(DATABASE);
    if !path.is_file() {
        return Err(format!(
            "There is no server database in {}.",
            data.display()
        ));
    }
    let db = InstanceDb::open(&path)
        .map_err(|e| format!("Can't open the database in {}: {e}", data.display()))?;
    let mut rows = db.audit_list(q)?;
    rows.reverse();
    if json {
        return serde_json::to_string_pretty(&rows).map_err(|e| e.to_string());
    }
    if rows.is_empty() {
        return Ok("Nothing in the audit log matches.".into());
    }
    Ok(rows.iter().map(line).collect::<Vec<_>>().join("\n"))
}

/// Who a row says acted.
fn who(e: &AuditEntry) -> String {
    let name = |name: &Option<String>, id: &Option<String>| {
        name.clone().or_else(|| id.clone()).unwrap_or_default()
    };
    let user = name(&e.user_name, &e.user_id);
    let device = name(&e.device_name, &e.device_id);
    match e.actor {
        AuditActor::Device if !user.is_empty() => format!("{user} on {device}"),
        AuditActor::Device => device,
        AuditActor::User => user,
        AuditActor::Trusted => "trusted computer".into(),
        AuditActor::Guest if !user.is_empty() => format!("guest {user}"),
        AuditActor::Guest => "guest".into(),
        AuditActor::Cli => "command line".into(),
        AuditActor::Anonymous => "-".into(),
    }
}

fn line(e: &AuditEntry) -> String {
    let at = Local
        .timestamp_millis_opt(e.at)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| e.at.to_string());
    let outcome = match e.outcome {
        AuditOutcome::Ok => "ok",
        AuditOutcome::Refused => "refused",
        AuditOutcome::Failed => "failed",
    };
    let mut what = e.action.clone();
    if let Some(t) = &e.target {
        what.push(' ');
        what.push_str(t);
    }
    format!(
        "{at}  {:<24} {:<16} {:<40} {outcome}",
        who(e),
        e.peer.as_deref().unwrap_or("-"),
        what
    )
}

/// Note that the command line did `action` to `target`. A server not set
/// up yet has nothing to note it in; a failure is only logged.
pub fn record_cli(data: &Path, action: &str, target: Option<&str>) {
    let path = data.join(DATABASE);
    if !path.is_file() {
        return;
    }
    let mut e = NewAuditEntry::new(AuditActor::Cli, action, AuditOutcome::Ok);
    e.target = target.map(str::to_string);
    if let Err(err) = InstanceDb::open(&path).and_then(|db| db.audit_add(&e)) {
        log::warn!("[audit] {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_takes_an_age_or_a_time() {
        let now = Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap();
        let ms = now.timestamp_millis();
        assert_eq!(parse_since("30m", now).unwrap(), ms - 30 * 60_000);
        assert_eq!(parse_since("24h", now).unwrap(), ms - 86_400_000);
        assert_eq!(parse_since("7D", now).unwrap(), ms - 7 * 86_400_000);
        assert_eq!(
            parse_since("2026-12-01T10:00:00Z", now).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0)
                .unwrap()
                .timestamp_millis()
        );
        let local = Local
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_since("2026-12-01", now).unwrap(), local);
        assert_eq!(
            parse_since("2026-12-01 14:30", now).unwrap(),
            local + (14 * 60 + 30) * 60_000
        );
        for bad in ["yesterday", "7y", "", "2026-13-01"] {
            assert!(parse_since(bad, now).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_command_line_reads_and_writes_the_log() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path(), &AuditQuery::default(), false).is_err());
        let db = InstanceDb::open(&dir.path().join(DATABASE)).unwrap();
        let mut e = NewAuditEntry::new(AuditActor::Device, "user_set_password", AuditOutcome::Ok);
        e.user_name = Some("ann".into());
        e.device_name = Some("laptop".into());
        e.peer = Some("192.0.2.7".into());
        e.target = Some("u2".into());
        db.audit_add(&e).unwrap();
        drop(db);
        record_cli(dir.path(), "user_add", Some("bob"));

        let text = list(dir.path(), &AuditQuery::default(), false).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("ann on laptop"), "{text}");
        assert!(lines[0].contains("192.0.2.7"), "{text}");
        assert!(lines[0].contains("user_set_password u2"), "{text}");
        assert!(lines[0].trim_end().ends_with("ok"), "{text}");
        assert!(lines[1].contains("command line"), "{text}");
        assert!(lines[1].contains("user_add bob"), "{text}");

        let q = AuditQuery {
            who: Some("ANN".into()),
            ..Default::default()
        };
        let json: serde_json::Value =
            serde_json::from_str(&list(dir.path(), &q, true).unwrap()).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["deviceName"], "laptop");
        assert_eq!(json[0]["outcome"], "ok");
    }
}
