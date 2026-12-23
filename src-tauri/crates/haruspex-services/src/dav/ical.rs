//! iCalendar → a flat shape the model can reason about.
//!
//! Everything here exists because a language model should never be handed raw
//! iCalendar. A `VEVENT` carrying `RRULE:FREQ=WEEKLY;BYDAY=TU` plus two
//! `EXDATE`s and a `RECURRENCE-ID` override is a small program, and asking a
//! model to execute it is a wrong answer waiting to happen — silently wrong,
//! on a question about the user's actual week.
//!
//! So recurrence is expanded here, over the window that was asked for, and what
//! comes out is a list of concrete occurrences with real start and end times.
//!
//! # Malformed input is skipped, never fatal
//!
//! One unparseable event in a calendar of four hundred must not fail the query.
//! Real calendars accumulate junk from a decade of clients, and "your calendar
//! could not be read" is a much worse answer than a list missing one entry.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use ical::property::Property;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::ical_zone::{Zone, Zones};
use super::vcard::unescape;

/// One concrete occurrence of an event, in the window that was requested.
///
/// Flat, like `EmailListing` — no nested components, no recurrence rules, no
/// iCalendar vocabulary. The model gets facts it can answer questions from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    /// The account this came from — the opaque UUID, echoed back verbatim.
    pub account_id: String,
    /// Its human label, so the model can match "my work calendar" without a
    /// separate lookup.
    pub account_label: String,
    /// The calendar within that account.
    pub calendar_name: String,

    /// `UID` from the source event. Shared by every occurrence of a recurring
    /// event, so it identifies the series rather than the instance.
    pub uid: String,
    pub summary: String,
    pub description: Option<String>,
    pub location: Option<String>,

    /// RFC 3339, in the user's local zone. The same convention `EmailListing`
    /// uses for dates.
    pub start: String,
    pub end: String,
    /// The zone the event was authored in, kept because "3pm Tokyo time" is
    /// sometimes the answer even after conversion.
    pub time_zone: Option<String>,

    /// All-day events have no meaningful time of day. Flagged rather than
    /// inferred from a midnight start, which a real timed event can also have.
    pub all_day: bool,

    pub organizer: Option<String>,
    #[serde(default)]
    pub attendees: Vec<String>,
    /// `CONFIRMED`, `TENTATIVE`, `CANCELLED`, when the event said.
    pub status: Option<String>,
    /// True when this occurrence came from a recurrence rule rather than being
    /// a one-off. Useful context for a model asked "is this every week?".
    pub recurring: bool,
}

/// Where the event came from, threaded through so every occurrence can name it.
#[derive(Clone, Debug)]
pub struct EventSource {
    pub account_id: String,
    pub account_label: String,
    pub calendar_name: String,
}

/// The most occurrences one recurring event may contribute to a window.
///
/// A daily rule over a year is 365 legitimate occurrences; a malformed or
/// hostile one (`FREQ=SECONDLY`) is unbounded. The cap is high enough that no
/// realistic calendar hits it and low enough that a bad rule cannot exhaust
/// memory answering "what's on this week".
const MAX_OCCURRENCES_PER_EVENT: u16 = 1000;

/// Parse an iCalendar document into concrete occurrences within `[from, to)`.
///
/// `local` is the zone times are converted into — the user's, resolved once by
/// the caller rather than read from the environment here, so tests are not at
/// the mercy of the machine running them.
pub fn parse_events(
    ics: &str,
    source: &EventSource,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    local: Tz,
) -> Vec<CalendarEvent> {
    let calendars = read_calendars(ics);
    let named = |name: &'static str| {
        calendars
            .iter()
            .flat_map(|c| &c.children)
            .filter(move |c| c.name == name)
    };
    let zones = Zones::read(named("VTIMEZONE"), local);
    let events: Vec<RawEvent> = named("VEVENT").filter_map(read_raw).collect();

    // A moved or edited occurrence of a series is its own VEVENT with the same
    // UID and a RECURRENCE-ID naming the slot it replaces. Those slots come out
    // of the series' expansion, or the meeting shows twice: once where it was,
    // once where it went.
    let mut replaced: HashMap<&str, Vec<DateTime<Utc>>> = HashMap::new();
    for raw in &events {
        if let Some(slot) = raw
            .recurrence_id
            .as_ref()
            .and_then(|r| r.instant(&zones, None))
        {
            replaced.entry(&raw.uid).or_default().push(slot);
        }
    }

    // A single bad VEVENT is skipped; the rest of the calendar still answers
    // the question.
    let mut out: Vec<CalendarEvent> = events
        .iter()
        .flat_map(|raw| expand_event(raw, source, from, to, &zones, &replaced))
        .collect();
    out.sort_by(|a, b| a.start.cmp(&b.start));
    out
}

/// One `BEGIN`…`END` block: its own lines, and the blocks inside it.
#[derive(Debug, Default)]
pub(super) struct Component {
    pub(super) name: String,
    pub(super) children: Vec<Component>,
    properties: Vec<Property>,
}

impl Component {
    /// Every line called `name`, with its value.
    pub(super) fn all<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = (&'a Property, &'a str)> {
        self.properties
            .iter()
            .filter(move |p| p.name.eq_ignore_ascii_case(name))
            .filter_map(|p| Some((p, p.value.as_deref()?)))
    }

    /// The value of the first line called `name`.
    pub(super) fn value(&self, name: &str) -> Option<&str> {
        self.properties
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .and_then(|p| p.value.as_deref())
    }
}

/// The `VCALENDAR`s in a document.
///
/// Built from `ical`'s line reader rather than its `IcalParser`, which gives
/// up on the whole calendar at the first line it cannot read or block it does
/// not know. Here an unreadable line costs that line, and a block with no
/// `END` closes when its parent does or when the next of its kind begins.
pub(super) fn read_calendars(ics: &str) -> Vec<Component> {
    // The blocks still open, outermost first, under one that holds them all.
    let mut open = vec![Component::default()];
    for property in ical::PropertyParser::from_reader(ics.as_bytes()).flatten() {
        let edge = property.name.to_ascii_uppercase();
        if edge != "BEGIN" && edge != "END" {
            if let Some(current) = open.last_mut() {
                current.properties.push(property);
            }
            continue;
        }
        let name = property.value.unwrap_or_default().trim().to_uppercase();
        if name.is_empty() {
            continue;
        }
        if let Some(depth) = open.iter().rposition(|c| c.name == name) {
            close_to(&mut open, depth);
        }
        if edge == "BEGIN" {
            open.push(Component {
                name,
                ..Component::default()
            });
        }
    }
    close_to(&mut open, 1);
    let mut found = open.pop().unwrap_or_default().children;
    found.retain(|c| c.name == "VCALENDAR");
    found
}

/// Close open blocks into their parents until `depth` are left.
fn close_to(open: &mut Vec<Component>, depth: usize) {
    while open.len() > depth {
        if let (Some(done), Some(parent)) = (open.pop(), open.last_mut()) {
            parent.children.push(done);
        }
    }
}

/// A date or date-time as the file wrote it, with the zone it named.
struct Stamp {
    value: String,
    tzid: Option<String>,
    is_date: bool,
}

impl Stamp {
    fn of(property: &Property, value: &str) -> Self {
        let param = |name: &str| {
            property
                .params
                .iter()
                .flatten()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.first().cloned())
        };
        Self {
            value: value.to_string(),
            tzid: param("TZID"),
            // Some writers leave `VALUE=DATE` off a plain date.
            is_date: param("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
                || parse_date(value).is_some(),
        }
    }

    /// What the clock says, and whose clock it is.
    ///
    /// `20260907T140000Z` is UTC. `20260907T140000` is in its `TZID`'s zone,
    /// else in `or_tzid`'s, else the user's, which is what every client does
    /// with a "floating" time. A date is midnight in the user's zone.
    fn wall<'a>(
        &self,
        zones: &'a Zones,
        or_tzid: Option<&str>,
    ) -> Option<(NaiveDateTime, Zone<'a>)> {
        if self.is_date {
            let midnight = parse_date(&self.value)?.and_hms_opt(0, 0, 0)?;
            return Some((midnight, Zone::Named(zones.local)));
        }
        let (naive, is_utc) = parse_stamp(&self.value)?;
        let zone = if is_utc {
            Zone::Named(Tz::UTC)
        } else {
            zones.get(self.tzid.as_deref().or(or_tzid))
        };
        Some((naive, zone))
    }

    fn instant(&self, zones: &Zones, or_tzid: Option<&str>) -> Option<DateTime<Utc>> {
        let (naive, zone) = self.wall(zones, or_tzid)?;
        zone.to_utc(naive)
    }
}

/// The properties we care about, pulled out of ical's untyped property list.
struct RawEvent {
    uid: String,
    summary: String,
    description: Option<String>,
    location: Option<String>,
    organizer: Option<String>,
    attendees: Vec<String>,
    status: Option<String>,
    dtstart: Stamp,
    dtend: Option<Stamp>,
    duration: Option<String>,
    rrule: Option<String>,
    /// Dates added to the series, beside its rule or instead of one.
    rdates: Vec<Stamp>,
    exdates: Vec<Stamp>,
    /// Set on an override of one occurrence of a series: the slot it replaces.
    recurrence_id: Option<Stamp>,
}

fn read_raw(event: &Component) -> Option<RawEvent> {
    let one = |name: &str| event.value(name).map(str::to_string).and_then(non_empty);
    // Only these three are TEXT that people write, where a comma or a line
    // break is escaped.
    let text = |name: &str| event.value(name).map(unescape).and_then(non_empty);
    let stamp = |name: &str| event.all(name).next().map(|(p, value)| Stamp::of(p, value));
    let stamps = |name: &str| {
        event
            .all(name)
            // An added date can be a period, `start/end`.
            .flat_map(|(p, values)| {
                values
                    .split(',')
                    .filter_map(|v| v.split('/').next())
                    .map(|v| Stamp::of(p, v))
            })
            .collect()
    };
    Some(RawEvent {
        uid: event.value("UID").unwrap_or_default().to_string(),
        summary: text("SUMMARY").unwrap_or_default(),
        description: text("DESCRIPTION"),
        location: text("LOCATION"),
        organizer: one("ORGANIZER").and_then(|v| non_empty(strip_mailto(&v))),
        attendees: event
            .all("ATTENDEE")
            .filter_map(|(_, v)| non_empty(strip_mailto(v)))
            .collect(),
        status: one("STATUS"),
        // An event with no start is not an event. Everything else can be
        // missing.
        dtstart: stamp("DTSTART")?,
        dtend: stamp("DTEND"),
        duration: one("DURATION"),
        rrule: one("RRULE"),
        rdates: stamps("RDATE"),
        exdates: stamps("EXDATE"),
        recurrence_id: stamp("RECURRENCE-ID"),
    })
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// `mailto:someone@example.com` → `someone@example.com`.
///
/// Attendees and organizers are almost always mailto URIs, and the scheme is
/// noise to a model being asked "who is coming".
fn strip_mailto(value: &str) -> String {
    value
        .strip_prefix("mailto:")
        .or_else(|| value.strip_prefix("MAILTO:"))
        .unwrap_or(value)
        .to_string()
}

/// `20260907T140000`, and whether a `Z` made it UTC.
pub(super) fn parse_stamp(value: &str) -> Option<(NaiveDateTime, bool)> {
    let value = value.trim();
    let (digits, is_utc) = match value.strip_suffix('Z') {
        Some(rest) => (rest, true),
        None => (value, false),
    };
    let naive = NaiveDateTime::parse_from_str(digits, "%Y%m%dT%H%M%S").ok()?;
    Some((naive, is_utc))
}

/// Parse a `VALUE=DATE` value: `20260907`.
fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.trim(), "%Y%m%d").ok()
}

/// Parse an iCalendar `DURATION` (`PT1H30M`, `P1D`, `-PT15M`).
fn parse_duration(value: &str) -> Option<Duration> {
    let value = value.trim();
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, value.strip_prefix('+').unwrap_or(value)),
    };
    let rest = rest.strip_prefix('P')?;
    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (rest, None),
    };

    let mut seconds = 0i64;
    let mut number = String::new();
    for ch in date_part.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        // An `i32` is 68 years of seconds, and cannot overflow the sum.
        let n: i64 = number.parse::<i32>().ok()?.into();
        number.clear();
        seconds += match ch {
            'W' => n * 7 * 86_400,
            'D' => n * 86_400,
            _ => return None,
        };
    }
    if let Some(time_part) = time_part {
        for ch in time_part.chars() {
            if ch.is_ascii_digit() {
                number.push(ch);
                continue;
            }
            let n: i64 = number.parse::<i32>().ok()?.into();
            number.clear();
            seconds += match ch {
                'H' => n * 3600,
                'M' => n * 60,
                'S' => n,
                _ => return None,
            };
        }
    }
    number.is_empty().then(|| Duration::seconds(sign * seconds))
}

/// How long each occurrence lasts.
#[derive(Clone, Copy)]
enum Length {
    /// All-day events count days, not hours: the day clocks change is 23 or 25
    /// hours long, and still one day.
    Days(i64),
    Exact(Duration),
}

impl Length {
    /// From `DTEND`, `DURATION`, or the defaults the spec gives when neither
    /// is present.
    fn of(raw: &RawEvent, start: (NaiveDateTime, DateTime<Utc>), zones: &Zones) -> Self {
        let tzid = raw.dtstart.tzid.as_deref();
        let duration = raw.duration.as_deref().and_then(parse_duration);
        if raw.dtstart.is_date {
            let days = raw
                .dtend
                .as_ref()
                .and_then(|end| end.wall(zones, tzid))
                .map(|(end, _)| (end.date() - start.0.date()).num_days())
                .filter(|days| *days > 0)
                .or(duration.map(|d| d.num_days()))
                .unwrap_or(1);
            // RFC 5545: an all-day event with no end is one day.
            return Length::Days(days.max(1));
        }
        let exact = raw
            .dtend
            .as_ref()
            // The end is in its own zone: a flight lands on another clock.
            .and_then(|end| end.instant(zones, tzid))
            .map(|end| end - start.1)
            .filter(|length| *length > Duration::zero())
            .or(duration.filter(|length| *length > Duration::zero()))
            // A timed event with no end is instantaneous. It still shows on
            // the right day, which is what the question is usually about.
            .unwrap_or(Duration::zero());
        Length::Exact(exact)
    }

    /// Roughly, for deciding how far back a running occurrence can have begun.
    fn rough(self) -> Duration {
        match self {
            Length::Days(days) => Duration::days(days),
            Length::Exact(length) => length,
        }
    }

    fn end(
        self,
        wall: NaiveDateTime,
        zone: Zone<'_>,
        start: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        match self {
            Length::Days(days) => zone.to_utc(wall.checked_add_signed(Duration::days(days))?),
            Length::Exact(length) => start.checked_add_signed(length),
        }
    }
}

/// Every occurrence of one `VEVENT` that falls inside the window.
fn expand_event(
    raw: &RawEvent,
    source: &EventSource,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    zones: &Zones,
    replaced: &HashMap<&str, Vec<DateTime<Utc>>>,
) -> Vec<CalendarEvent> {
    let is_override = raw.recurrence_id.is_some();
    let tzid = raw.dtstart.tzid.as_deref();

    // A start we cannot read means we cannot place the event on a day, so it
    // is skipped rather than guessed at.
    let Some((wall, zone)) = raw.dtstart.wall(zones, None) else {
        return Vec::new();
    };
    let Some(start) = zone.to_utc(wall) else {
        return Vec::new();
    };

    let length = Length::of(raw, (wall, start), zones);
    let mut excluded: Vec<DateTime<Utc>> = raw
        .exdates
        .iter()
        .filter_map(|e| e.instant(zones, tzid))
        .collect();
    // An override stands in for its slot; only the series loses that slot.
    if !is_override {
        if let Some(slots) = replaced.get(raw.uid.as_str()) {
            excluded.extend(slots);
        }
    }

    let mut starts: Vec<(NaiveDateTime, Zone<'_>)> = rule_starts(raw, wall, zone, length, from, to)
        .into_iter()
        .map(|wall| (wall, zone))
        .collect();
    starts.extend(raw.rdates.iter().filter_map(|r| r.wall(zones, tzid)));

    let show = |at: DateTime<Utc>| at.with_timezone(&zones.local).to_rfc3339();
    let mut seen = HashSet::new();
    starts
        .into_iter()
        .filter_map(|(wall, zone)| {
            let start = zone.to_utc(wall)?;
            Some((start, length.end(wall, zone, start)?))
        })
        .filter(|(start, _)| !excluded.contains(start))
        .filter(|(start, end)| *end > from && *start < to)
        // An added date can be one the rule already gives.
        .filter(|(start, _)| seen.insert(*start))
        .map(|(start, end)| CalendarEvent {
            account_id: source.account_id.clone(),
            account_label: source.account_label.clone(),
            calendar_name: source.calendar_name.clone(),
            uid: raw.uid.clone(),
            summary: raw.summary.clone(),
            description: raw.description.clone(),
            location: raw.location.clone(),
            start: show(start),
            end: show(end),
            time_zone: raw.dtstart.tzid.clone(),
            all_day: raw.dtstart.is_date,
            organizer: raw.organizer.clone(),
            attendees: raw.attendees.clone(),
            status: raw.status.clone(),
            recurring: raw.rrule.is_some() || !raw.rdates.is_empty() || is_override,
        })
        .collect()
}

/// The wall-clock starts this event's own date and rule contribute near the
/// window. The caller keeps the ones inside it.
///
/// A rule we cannot parse degrades to the single original occurrence rather
/// than dropping the event: a weekly meeting shown once is wrong, but a weekly
/// meeting shown never is worse.
fn rule_starts(
    raw: &RawEvent,
    start: NaiveDateTime,
    zone: Zone<'_>,
    length: Length,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<NaiveDateTime> {
    let Some(rule) = &raw.rrule else {
        return vec![start];
    };
    // An occurrence that began before the window can still be running in it.
    let first = from
        .checked_sub_signed(length.rough())
        .unwrap_or(DateTime::UNIX_EPOCH);
    // The window is exact in UTC and up to a clock change out on the wall.
    let slack = Duration::hours(3);
    repeats(
        start,
        rule,
        |at| zone.to_wall(at),
        zone.to_wall(first) - slack,
        zone.to_wall(to) + slack,
        MAX_OCCURRENCES_PER_EVENT,
    )
    .unwrap_or_else(|| vec![start])
}

/// The wall-clock times an `RRULE` gives between `after` and `before`, or
/// `None` when the rule cannot be read.
///
/// Expanded on the wall clock, not in UTC, which keeps the *UTC* time constant
/// and silently moves a 09:00 meeting to 10:00 for the half of the year on the
/// other side of a daylight-saving change. Calendars mean the wall clock. The
/// `rrule` crate is told the times are UTC only because UTC has no changes of
/// its own, so no day or hour is missing from it.
pub(super) fn repeats(
    start: NaiveDateTime,
    rule: &str,
    to_wall: impl Fn(DateTime<Utc>) -> NaiveDateTime,
    after: NaiveDateTime,
    before: NaiveDateTime,
    limit: u16,
) -> Option<Vec<NaiveDateTime>> {
    const FORMAT: &str = "%Y%m%dT%H%M%SZ";
    let rule = rule
        .split(';')
        .map(|part| match part.split_once('=') {
            Some((key, until)) if key.trim().eq_ignore_ascii_case("UNTIL") => {
                wall_until(until, &to_wall)
                    .map(|wall| format!("UNTIL={}", wall.format(FORMAT)))
                    .unwrap_or_else(|| part.to_string())
            }
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";");
    let utc = |wall: NaiveDateTime| rrule::Tz::UTC.from_utc_datetime(&wall);
    let set = format!("DTSTART:{}\nRRULE:{rule}", start.format(FORMAT))
        .parse::<rrule::RRuleSet>()
        .ok()?
        .after(utc(after))
        .before(utc(before));
    Some(
        set.all(limit)
            .dates
            .into_iter()
            .map(|d| d.naive_utc())
            .collect(),
    )
}

/// An `UNTIL` on the event's wall clock. A date, which is what an all-day
/// series has, includes that whole day.
fn wall_until(
    value: &str,
    to_wall: impl Fn(DateTime<Utc>) -> NaiveDateTime,
) -> Option<NaiveDateTime> {
    if let Some(date) = parse_date(value) {
        return date.and_hms_opt(23, 59, 59);
    }
    let (naive, is_utc) = parse_stamp(value)?;
    Some(if is_utc {
        to_wall(Utc.from_utc_datetime(&naive))
    } else {
        naive
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> EventSource {
        EventSource {
            account_id: "acct-1".into(),
            account_label: "Fastmail".into(),
            calendar_name: "Personal".into(),
        }
    }

    fn window(from: &str, to: &str) -> (DateTime<Utc>, DateTime<Utc>) {
        (
            DateTime::parse_from_rfc3339(from)
                .unwrap()
                .with_timezone(&Utc),
            DateTime::parse_from_rfc3339(to)
                .unwrap()
                .with_timezone(&Utc),
        )
    }

    fn ics(body: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}\r\nEND:VCALENDAR\r\n")
    }

    const UTC_TZ: Tz = chrono_tz::UTC;

    #[test]
    fn a_simple_timed_event_comes_back_normalized() {
        let doc = ics(
            "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Standup\r\nLOCATION:Room 3\r\n\
             DTSTART:20260907T140000Z\r\nDTEND:20260907T143000Z\r\nEND:VEVENT",
        );
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);

        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.summary, "Standup");
        assert_eq!(e.location.as_deref(), Some("Room 3"));
        assert_eq!(e.account_label, "Fastmail");
        assert_eq!(e.calendar_name, "Personal");
        assert!(e.start.starts_with("2026-09-07T14:00:00"));
        assert!(e.end.starts_with("2026-09-07T14:30:00"));
        assert!(!e.all_day);
        assert!(!e.recurring);
    }

    #[test]
    fn an_all_day_event_is_flagged_rather_than_inferred() {
        // A timed event can also start at midnight, so the flag has to come
        // from VALUE=DATE rather than from the time being 00:00.
        let doc = ics("BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:Holiday\r\n\
             DTSTART;VALUE=DATE:20260907\r\nEND:VEVENT");
        let (from, to) = window("2026-09-06T00:00:00Z", "2026-09-09T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert_eq!(events.len(), 1);
        assert!(events[0].all_day);
        // No DTEND on an all-day event means one day, per RFC 5545.
        assert!(events[0].end.starts_with("2026-09-08T00:00:00"));

        let timed = ics("BEGIN:VEVENT\r\nUID:3\r\nSUMMARY:Midnight call\r\n\
             DTSTART:20260907T000000Z\r\nDTEND:20260907T010000Z\r\nEND:VEVENT");
        let events = parse_events(&timed, &source(), from, to, UTC_TZ);
        assert!(!events[0].all_day);
    }

    #[test]
    fn a_multi_day_event_appears_when_the_window_catches_its_middle() {
        // Asking "what's on Wednesday" must find a conference that started on
        // Monday. Filtering on the start alone would miss it.
        let doc = ics("BEGIN:VEVENT\r\nUID:4\r\nSUMMARY:Conference\r\n\
             DTSTART:20260907T090000Z\r\nDTEND:20260910T170000Z\r\nEND:VEVENT");
        let (from, to) = window("2026-09-09T00:00:00Z", "2026-09-10T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert_eq!(events.len(), 1, "a conference spanning the window is on it");
    }

    #[test]
    fn a_weekly_rule_is_expanded_into_real_occurrences() {
        // The whole reason this module exists: a model handed
        // "RRULE:FREQ=WEEKLY" and asked what is on next Tuesday gets it wrong.
        let doc = ics("BEGIN:VEVENT\r\nUID:5\r\nSUMMARY:Weekly sync\r\n\
             DTSTART:20260901T100000Z\r\nDTEND:20260901T110000Z\r\n\
             RRULE:FREQ=WEEKLY;BYDAY=TU\r\nEND:VEVENT");
        let (from, to) = window("2026-09-01T00:00:00Z", "2026-09-29T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);

        assert_eq!(events.len(), 4, "four Tuesdays in the window");
        assert!(events.iter().all(|e| e.recurring));
        assert!(
            events.iter().all(|e| e.uid == "5"),
            "the UID names the series"
        );
        assert!(events[0].start.starts_with("2026-09-01"));
        assert!(events[3].start.starts_with("2026-09-22"));
    }

    #[test]
    fn a_moved_occurrence_replaces_its_slot_instead_of_doubling() {
        // Google exports "this week's sync moved to Thursday" as a second
        // VEVENT with the same UID and a RECURRENCE-ID naming the Tuesday.
        let doc = ics("BEGIN:VEVENT\r\nUID:7\r\nSUMMARY:Weekly sync\r\n\
             DTSTART;TZID=Europe/London:20260901T100000\r\nDTEND;TZID=Europe/London:20260901T110000\r\n\
             RRULE:FREQ=WEEKLY;BYDAY=TU\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:7\r\nSUMMARY:Weekly sync (moved)\r\n\
             RECURRENCE-ID;TZID=Europe/London:20260908T100000\r\n\
             DTSTART;TZID=Europe/London:20260910T150000\r\nDTEND;TZID=Europe/London:20260910T160000\r\n\
             END:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-14T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);

        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].summary, "Weekly sync (moved)");
        assert!(
            events[0].start.starts_with("2026-09-10T14:00"),
            "{}",
            events[0].start
        );
        assert!(events[0].recurring, "still part of the series");
    }

    #[test]
    fn an_override_only_touches_its_own_series() {
        // Another series at the same time is not replaced by someone else's
        // override.
        let doc = ics("BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:A\r\n\
             DTSTART:20260901T100000Z\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:b\r\nSUMMARY:B\r\n\
             DTSTART:20260901T100000Z\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:A moved\r\nRECURRENCE-ID:20260908T100000Z\r\n\
             DTSTART:20260908T120000Z\r\nEND:VEVENT");
        let (from, to) = window("2026-09-08T00:00:00Z", "2026-09-09T00:00:00Z");
        let mut names: Vec<_> = parse_events(&doc, &source(), from, to, UTC_TZ)
            .into_iter()
            .map(|e| e.summary)
            .collect();
        names.sort();
        assert_eq!(names, ["A moved", "B"]);
    }

    #[test]
    fn an_exdate_removes_the_occurrence_it_names() {
        let doc = ics("BEGIN:VEVENT\r\nUID:6\r\nSUMMARY:Weekly sync\r\n\
             DTSTART:20260901T100000Z\r\nDTEND:20260901T110000Z\r\n\
             RRULE:FREQ=WEEKLY;BYDAY=TU\r\nEXDATE:20260908T100000Z\r\nEND:VEVENT");
        let (from, to) = window("2026-09-01T00:00:00Z", "2026-09-29T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);

        assert_eq!(events.len(), 3, "the cancelled week is gone");
        assert!(!events.iter().any(|e| e.start.starts_with("2026-09-08")));
    }

    #[test]
    fn a_bounded_rule_stops_where_it_says() {
        let doc = ics("BEGIN:VEVENT\r\nUID:7\r\nSUMMARY:Standup\r\n\
             DTSTART:20260901T100000Z\r\nDTEND:20260901T101500Z\r\n\
             RRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT");
        let (from, to) = window("2026-09-01T00:00:00Z", "2026-10-01T00:00:00Z");
        assert_eq!(parse_events(&doc, &source(), from, to, UTC_TZ).len(), 3);
    }

    #[test]
    fn a_zoned_event_converts_into_the_users_zone() {
        let doc = ics("BEGIN:VEVENT\r\nUID:8\r\nSUMMARY:Tokyo call\r\n\
             DTSTART;TZID=Asia/Tokyo:20260907T150000\r\n\
             DTEND;TZID=Asia/Tokyo:20260907T160000\r\nEND:VEVENT");
        let (from, to) = window("2026-09-06T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, chrono_tz::America::New_York);

        assert_eq!(events.len(), 1);
        // 15:00 Tokyo is 02:00 New York the same day.
        assert!(
            events[0].start.starts_with("2026-09-07T02:00:00"),
            "{}",
            events[0].start
        );
        // The authored zone survives the conversion — "3pm Tokyo time" is
        // sometimes the answer.
        assert_eq!(events[0].time_zone.as_deref(), Some("Asia/Tokyo"));
    }

    #[test]
    fn a_recurring_event_keeps_its_wall_clock_time_across_a_dst_boundary() {
        // US DST ended 2026-11-01. A 09:00 New York meeting is 13:00 UTC
        // before and 14:00 UTC after; a naive UTC expansion would drift it an
        // hour and answer the wrong thing for half the year.
        let doc = ics("BEGIN:VEVENT\r\nUID:9\r\nSUMMARY:Morning sync\r\n\
             DTSTART;TZID=America/New_York:20261026T090000\r\n\
             DTEND;TZID=America/New_York:20261026T093000\r\n\
             RRULE:FREQ=WEEKLY;BYDAY=MO;COUNT=3\r\nEND:VEVENT");
        let (from, to) = window("2026-10-01T00:00:00Z", "2026-12-01T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, chrono_tz::America::New_York);

        assert_eq!(events.len(), 3);
        for event in &events {
            assert!(
                event.start.contains("T09:00:00"),
                "every occurrence should stay at 09:00 local, got {}",
                event.start
            );
        }
    }

    #[test]
    fn a_duration_is_used_when_there_is_no_end() {
        let doc = ics("BEGIN:VEVENT\r\nUID:10\r\nSUMMARY:Focus\r\n\
             DTSTART:20260907T090000Z\r\nDURATION:PT1H30M\r\nEND:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert!(events[0].end.starts_with("2026-09-07T10:30:00"));
    }

    #[test]
    fn durations_parse_in_the_forms_calendars_actually_emit() {
        assert_eq!(parse_duration("PT1H"), Some(Duration::hours(1)));
        assert_eq!(parse_duration("PT30M"), Some(Duration::minutes(30)));
        assert_eq!(parse_duration("P1D"), Some(Duration::days(1)));
        assert_eq!(parse_duration("P1W"), Some(Duration::weeks(1)));
        assert_eq!(parse_duration("PT1H30M"), Some(Duration::minutes(90)));
        assert_eq!(parse_duration("-PT15M"), Some(Duration::minutes(-15)));
        assert_eq!(parse_duration("nonsense"), None);
        assert_eq!(parse_duration("P"), Some(Duration::zero()));
    }

    #[test]
    fn attendees_and_organizers_lose_their_mailto_scheme() {
        // "who is coming" should not be answered with a URI scheme.
        let doc = ics("BEGIN:VEVENT\r\nUID:11\r\nSUMMARY:Review\r\n\
             DTSTART:20260907T140000Z\r\nDTEND:20260907T150000Z\r\n\
             ORGANIZER:mailto:boss@example.com\r\n\
             ATTENDEE:mailto:a@example.com\r\nATTENDEE:mailto:b@example.com\r\nEND:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert_eq!(events[0].organizer.as_deref(), Some("boss@example.com"));
        assert_eq!(events[0].attendees, vec!["a@example.com", "b@example.com"]);
    }

    #[test]
    fn a_malformed_event_is_skipped_and_the_rest_survive() {
        // Real calendars accumulate junk from a decade of clients. "Your
        // calendar could not be read" is a much worse answer than a list
        // missing one entry.
        let doc = ics("BEGIN:VEVENT\r\nUID:good\r\nSUMMARY:Real\r\n\
             DTSTART:20260907T140000Z\r\nDTEND:20260907T150000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:bad\r\nSUMMARY:Broken\r\nDTSTART:not-a-date\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:nostart\r\nSUMMARY:No start at all\r\nEND:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].uid, "good");
    }

    #[test]
    fn events_come_back_in_time_order() {
        let doc = ics("BEGIN:VEVENT\r\nUID:late\r\nSUMMARY:Late\r\n\
             DTSTART:20260907T160000Z\r\nDTEND:20260907T170000Z\r\nEND:VEVENT\r\n\
             BEGIN:VEVENT\r\nUID:early\r\nSUMMARY:Early\r\n\
             DTSTART:20260907T090000Z\r\nDTEND:20260907T100000Z\r\nEND:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        let events = parse_events(&doc, &source(), from, to, UTC_TZ);
        assert_eq!(events[0].uid, "early");
        assert_eq!(events[1].uid, "late");
    }

    #[test]
    fn an_event_outside_the_window_is_not_returned() {
        let doc = ics("BEGIN:VEVENT\r\nUID:12\r\nSUMMARY:Last month\r\n\
             DTSTART:20260801T140000Z\r\nDTEND:20260801T150000Z\r\nEND:VEVENT");
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        assert!(parse_events(&doc, &source(), from, to, UTC_TZ).is_empty());
    }

    #[test]
    fn an_empty_or_junk_document_yields_nothing_rather_than_failing() {
        let (from, to) = window("2026-09-07T00:00:00Z", "2026-09-08T00:00:00Z");
        assert!(parse_events("", &source(), from, to, UTC_TZ).is_empty());
        assert!(parse_events("not iCalendar at all", &source(), from, to, UTC_TZ).is_empty());
    }

    fn read(events: &str, from: &str, to: &str, local: Tz) -> Vec<CalendarEvent> {
        let (from, to) = window(from, to);
        parse_events(
            &ics(&events.replace('\n', "\r\n")),
            &source(),
            from,
            to,
            local,
        )
    }

    fn starts(events: &[CalendarEvent]) -> Vec<&str> {
        events.iter().map(|e| e.start.as_str()).collect()
    }

    const NEW_YORK: Tz = chrono_tz::America::New_York;

    #[test]
    fn a_repeating_meeting_is_listed_while_it_runs() {
        let weekly = "BEGIN:VEVENT\nUID:w\nDTSTART;TZID=America/New_York:20260901T100000\n\
             DTEND;TZID=America/New_York:20260901T110000\nRRULE:FREQ=WEEKLY\nEND:VEVENT";
        // 10:20 in New York, on the second Tuesday.
        let to = "2026-09-08T22:00:00Z";
        let now = read(weekly, "2026-09-08T14:20:00Z", to, NEW_YORK);
        assert_eq!(starts(&now), ["2026-09-08T10:00:00-04:00"]);
        // Over at 11:00.
        assert!(read(weekly, "2026-09-08T15:00:00Z", to, NEW_YORK).is_empty());
    }

    #[test]
    fn a_yearly_all_day_event_is_listed_during_its_day() {
        let birthday = "BEGIN:VEVENT\nUID:b\nDTSTART;VALUE=DATE:20200908\n\
             DTEND;VALUE=DATE:20200909\nRRULE:FREQ=YEARLY\nEND:VEVENT";
        let events = read(
            birthday,
            "2026-09-08T14:00:00Z",
            "2026-09-09T02:00:00Z",
            NEW_YORK,
        );
        assert_eq!(starts(&events), ["2026-09-08T00:00:00-04:00"]);
        assert_eq!(events[0].end, "2026-09-09T00:00:00-04:00");
    }

    #[test]
    fn a_series_can_end_on_a_date() {
        let series = |start: &str, until: &str| {
            let event = format!(
                "BEGIN:VEVENT\nUID:u\nDTSTART{start}\nRRULE:FREQ=WEEKLY;UNTIL={until}\nEND:VEVENT"
            );
            read(
                &event,
                "2026-09-01T00:00:00Z",
                "2026-10-15T00:00:00Z",
                NEW_YORK,
            )
            .len()
        };
        let all_day = ";VALUE=DATE:20260901";
        let timed = ";TZID=America/New_York:20260901T210000";
        assert_eq!(series(all_day, "20260922"), 4);
        assert_eq!(series(all_day, "20260921"), 3);
        // A date includes the whole of its day, in the event's zone.
        assert_eq!(series(timed, "20260922"), 4);
        assert_eq!(series(timed, "20260922T210000"), 4);
        assert_eq!(series(timed, "20260923T010000Z"), 4);
        assert_eq!(series(timed, "20260923T005959Z"), 3);
    }

    #[test]
    fn an_all_day_series_keeps_its_days_across_a_clock_change() {
        let daily = "BEGIN:VEVENT\nUID:d\nDTSTART;VALUE=DATE:20261030\n\
             RRULE:FREQ=DAILY;COUNT=4\nEND:VEVENT";
        let events = read(
            daily,
            "2026-10-29T00:00:00Z",
            "2026-11-10T00:00:00Z",
            NEW_YORK,
        );
        let days: Vec<_> = events
            .iter()
            .map(|e| (&e.start[..13], &e.end[..13]))
            .collect();
        assert_eq!(
            days,
            [
                ("2026-10-30T00", "2026-10-31T00"),
                ("2026-10-31T00", "2026-11-01T00"),
                ("2026-11-01T00", "2026-11-02T00"),
                ("2026-11-02T00", "2026-11-03T00"),
            ]
        );
    }

    #[test]
    fn an_all_day_event_is_kept_on_a_day_with_no_midnight() {
        // Chile's clocks went from 00:00 to 01:00 on 6 September 2026.
        let santiago = chrono_tz::America::Santiago;
        let at = |rule: &str| {
            let event =
                format!("BEGIN:VEVENT\nUID:h\nDTSTART;VALUE=DATE:20260906\n{rule}END:VEVENT");
            read(
                &event,
                "2026-09-05T00:00:00Z",
                "2026-09-20T00:00:00Z",
                santiago,
            )
        };
        let once = at("");
        assert_eq!(starts(&once), ["2026-09-06T01:00:00-03:00"]);
        assert_eq!(once[0].end, "2026-09-07T00:00:00-03:00");
        assert_eq!(at("RRULE:FREQ=WEEKLY\n").len(), 2);
    }

    /// A `VTIMEZONE` for US Eastern time, and a 09:00 event in it.
    fn outlook(tzid: &str) -> String {
        format!(
            "BEGIN:VTIMEZONE\nTZID:{tzid}\n\
             BEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\n\
             RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\n\
             BEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\n\
             RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
             BEGIN:VEVENT\nUID:o\nDTSTART;TZID={tzid}:20261026T090000\n\
             DTEND;TZID={tzid}:20261026T100000\n\
             RRULE:FREQ=WEEKLY;COUNT=3\nEXDATE;TZID={tzid}:20261109T090000\nEND:VEVENT"
        )
    }

    #[test]
    fn outlooks_zones_keep_the_events_time() {
        // One name is Windows', one is only defined by the file. Either way the
        // meeting stays at 09:00 Eastern when the clocks go back.
        for tzid in ["Eastern Standard Time", "Customized Time Zone"] {
            let events = read(
                &outlook(tzid),
                "2026-10-20T00:00:00Z",
                "2026-12-01T00:00:00Z",
                UTC_TZ,
            );
            assert_eq!(
                starts(&events),
                ["2026-10-26T13:00:00+00:00", "2026-11-02T14:00:00+00:00"],
                "{tzid}"
            );
            assert_eq!(events[0].end, "2026-10-26T14:00:00+00:00", "{tzid}");
        }
    }

    #[test]
    fn an_end_in_another_zone_is_read_in_that_zone() {
        let flight = "BEGIN:VEVENT\nUID:f\nDTSTART;TZID=America/New_York:20260907T180000\n\
             DTEND;TZID=Europe/London:20260908T060000\nEND:VEVENT";
        let events = read(
            flight,
            "2026-09-07T00:00:00Z",
            "2026-09-09T00:00:00Z",
            NEW_YORK,
        );
        assert_eq!(events[0].end, "2026-09-08T01:00:00-04:00");
    }

    #[test]
    fn added_dates_join_the_series_once_each() {
        let class = "BEGIN:VEVENT\nUID:r\nDTSTART:20260901T100000Z\nDTEND:20260901T110000Z\n\
             RRULE:FREQ=WEEKLY;COUNT=2\n\
             RDATE:20260910T100000Z,20260908T100000Z\n\
             RDATE;TZID=America/New_York:20260911T060000\n\
             RDATE;VALUE=PERIOD:20260912T100000Z/PT1H\n\
             EXDATE:20260912T100000Z\nEND:VEVENT";
        let events = read(
            class,
            "2026-09-01T00:00:00Z",
            "2026-10-01T00:00:00Z",
            UTC_TZ,
        );
        let days: Vec<_> = events.iter().map(|e| &e.start[..10]).collect();
        assert_eq!(
            days,
            ["2026-09-01", "2026-09-08", "2026-09-10", "2026-09-11"]
        );
        assert!(events.iter().all(|e| e.recurring));
    }

    #[test]
    fn text_is_unescaped() {
        let event = "BEGIN:VEVENT\nUID:t\nDTSTART:20260907T140000Z\n\
             SUMMARY:Lunch\\, then coffee\\; bring notes\nLOCATION:Room 1\\, London\n\
             DESCRIPTION:https://us02web.zoom.us/j/123\\nMeeting ID\nEND:VEVENT";
        let events = read(
            event,
            "2026-09-07T00:00:00Z",
            "2026-09-08T00:00:00Z",
            UTC_TZ,
        );
        let e = &events[0];
        assert_eq!(e.summary, "Lunch, then coffee; bring notes");
        assert_eq!(e.location.as_deref(), Some("Room 1, London"));
        assert_eq!(
            e.description.as_deref(),
            Some("https://us02web.zoom.us/j/123\nMeeting ID")
        );
    }

    #[test]
    fn an_unreadable_line_or_block_costs_only_itself() {
        for bad in [
            "this line has no colon",
            "BEGIN:",
            "BEGIN:VALARM\nDESCRIPTION:not the event's",
            "BEGIN:X-UNKNOWN\nSUMMARY:not the event's\nEND:X-UNKNOWN",
            "DURATION:P99999999999999W",
        ] {
            let events = format!(
                "BEGIN:VEVENT\nUID:g\nDTSTART:20260907T140000Z\nEND:VEVENT\n\
                 BEGIN:VEVENT\nUID:j\nSUMMARY:Other\nDTSTART:20260907T160000Z\n{bad}\nEND:VEVENT\n\
                 BEGIN:VEVENT\nUID:k\nDTSTART:20260907T180000Z\nEND:VEVENT"
            );
            let found = read(
                &events,
                "2026-09-07T00:00:00Z",
                "2026-09-08T00:00:00Z",
                UTC_TZ,
            );
            let uids: Vec<_> = found.iter().map(|e| e.uid.as_str()).collect();
            assert_eq!(uids, ["g", "j", "k"], "{bad}");
            assert_eq!(found[1].summary, "Other", "{bad}");
            assert_eq!(found[1].description, None, "{bad}");
        }
    }
}
