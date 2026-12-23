//! What a `TZID` means.
//!
//! RFC 5545 says a `TZID` names a `VTIMEZONE` in the same file, and only by
//! habit is it also an IANA name. Outlook and Exchange write Windows names
//! ("Eastern Standard Time") or names of their own ("Customized Time Zone").
//! Reading those as the reader's own zone moves the meeting by hours with
//! nothing to show for it, so a name is looked up first, and the rules in the
//! file are used when the name says nothing.

use std::collections::HashMap;

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc,
};
use chrono_tz::Tz;

use super::ical::{parse_stamp, repeats, Component};

/// The years a file's own zone rules are worked out for.
const RULES_FROM: i32 = 1970;
const RULES_TO: i32 = 2100;

/// One change of a file-defined zone's offset.
#[derive(Clone, Debug)]
pub(super) struct Shift {
    at: DateTime<Utc>,
    from: FixedOffset,
    to: FixedOffset,
}

/// The zone a wall-clock time belongs to.
#[derive(Clone, Copy, Debug)]
pub(super) enum Zone<'a> {
    Named(Tz),
    /// Read from the file's `VTIMEZONE`. Never empty, in time order.
    Rules(&'a [Shift]),
}

impl Zone<'_> {
    fn offset_at(&self, at: DateTime<Utc>) -> FixedOffset {
        match self {
            Zone::Named(tz) => tz.offset_from_utc_datetime(&at.naive_utc()).fix(),
            Zone::Rules(shifts) => shifts
                .iter()
                .rev()
                .find(|s| s.at <= at)
                .map_or(shifts[0].from, |s| s.to),
        }
    }

    /// What a clock in this zone shows at `at`.
    pub(super) fn to_wall(self, at: DateTime<Utc>) -> NaiveDateTime {
        at.naive_utc() + self.offset_at(at)
    }

    /// The instant a clock in this zone shows `wall`.
    ///
    /// A time that happens twice (the hour that repeats when clocks go back)
    /// is the first of the two. One that never happens (the hour that is
    /// skipped when they go forward) is read with the offset before the
    /// change, as RFC 5545 says, which lands just after the gap: an all-day
    /// event starts at 01:00 where midnight does not exist.
    pub(super) fn to_utc(self, wall: NaiveDateTime) -> Option<DateTime<Utc>> {
        // No offset is further than a day from UTC, so the offsets a day
        // either side are the ones in force before and after any change.
        let day = Duration::days(1);
        let around = Utc.from_utc_datetime(&wall);
        let before = self.offset_at(around.checked_sub_signed(day)?);
        let after = self.offset_at(around.checked_add_signed(day)?);
        let read = |offset: FixedOffset| {
            wall.checked_sub_offset(offset)
                .map(|naive| Utc.from_utc_datetime(&naive))
        };
        [read(before), read(after)]
            .into_iter()
            .flatten()
            .filter(|at| self.to_wall(*at) == wall)
            .min()
            .or_else(|| read(before))
    }
}

/// When `date` begins on `local`'s clock.
pub(super) fn start_of_day(date: NaiveDate, local: Tz) -> Option<DateTime<Utc>> {
    Zone::Named(local).to_utc(date.and_hms_opt(0, 0, 0)?)
}

/// Every zone one iCalendar document can mean.
pub(super) struct Zones {
    /// The reader's own: what a time with no zone is in.
    pub(super) local: Tz,
    /// The file's `VTIMEZONE`s whose names mean nothing outside it.
    rules: HashMap<String, Vec<Shift>>,
}

impl Zones {
    pub(super) fn read<'a>(timezones: impl Iterator<Item = &'a Component>, local: Tz) -> Self {
        let rules = timezones
            .filter_map(|zone| {
                let id = zone.value("TZID")?;
                if named(id).is_some() {
                    return None;
                }
                let shifts = shifts_of(zone);
                (!shifts.is_empty()).then(|| (id.to_string(), shifts))
            })
            .collect();
        Self { local, rules }
    }

    /// The zone a `TZID` names; the reader's own when there is none, or when
    /// nothing says what it means.
    pub(super) fn get(&self, tzid: Option<&str>) -> Zone<'_> {
        let Some(id) = tzid else {
            return Zone::Named(self.local);
        };
        if let Some(tz) = named(id) {
            return Zone::Named(tz);
        }
        match self.rules.get(id) {
            Some(shifts) => Zone::Rules(shifts),
            None => Zone::Named(self.local),
        }
    }
}

/// A zone by name: IANA's, Windows', or IANA's behind a vendor's prefix
/// (`/mozilla.org/20070129_1/Europe/London`).
fn named(id: &str) -> Option<Tz> {
    let id = id.trim();
    if let Ok(tz) = id.parse() {
        return Some(tz);
    }
    if let Some((_, iana)) = WINDOWS_ZONES
        .iter()
        .find(|(windows, _)| windows.eq_ignore_ascii_case(id))
    {
        return iana.parse().ok();
    }
    id.match_indices('/')
        .map(|(i, _)| &id[i + 1..])
        .filter(|rest| rest.contains('/'))
        .find_map(|rest| rest.parse().ok())
}

/// A `VTIMEZONE`'s changes of offset, in time order.
fn shifts_of(zone: &Component) -> Vec<Shift> {
    let mut shifts = Vec::new();
    for part in &zone.children {
        let read = || {
            let start = parse_stamp(part.value("DTSTART")?)?.0;
            let from = parse_offset(part.value("TZOFFSETFROM")?)?;
            let to = parse_offset(part.value("TZOFFSETTO")?)?;
            Some((start, from, to))
        };
        let Some((start, from, to)) = read() else {
            continue;
        };
        let mut onsets = vec![start];
        if let Some(rule) = part.value("RRULE") {
            // Outlook starts its rules in 1601. Four centuries of changes
            // nobody asks about are skipped.
            let first = start
                .with_year(start.year().max(RULES_FROM))
                .unwrap_or(start);
            let to_wall = |at: DateTime<Utc>| at.naive_utc() + from;
            onsets.extend(
                repeats(first, rule, to_wall, first, last_onset(), u16::MAX).unwrap_or_default(),
            );
        }
        for (_, dates) in part.all("RDATE") {
            onsets.extend(dates.split(',').filter_map(parse_stamp).map(|(at, _)| at));
        }
        shifts.extend(onsets.into_iter().filter_map(|onset| {
            Some(Shift {
                at: Utc.from_utc_datetime(&onset.checked_sub_offset(from)?),
                from,
                to,
            })
        }));
    }
    shifts.sort_by_key(|s| s.at);
    shifts
}

fn last_onset() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(RULES_TO, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .expect("a real date")
}

/// `-0500`, `+0545`, and the rare `+012345`.
fn parse_offset(value: &str) -> Option<FixedOffset> {
    let value = value.trim();
    let (sign, digits) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    if !matches!(digits.len(), 4 | 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part = |i: usize| digits.get(i..i + 2).map_or(Some(0), |d| d.parse().ok());
    let seconds: i32 = part(0)? * 3600 + part(2)? * 60 + part(4)?;
    FixedOffset::east_opt(sign * seconds)
}

/// Windows' zone names and the IANA zone each one stands for, from the
/// Unicode CLDR's `windowsZones.xml` (its default territory for each).
#[rustfmt::skip]
const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Alberta Standard Time", "America/Edmonton"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Bahia Standard Time", "America/Bahia"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("British Columbia Standard Time", "America/Vancouver"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Asia Standard Time", "Asia/Bishkek"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Central Standard Time", "America/Chicago"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Cuba Standard Time", "America/Havana"),
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Eastern Standard Time", "America/New_York"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenland Standard Time", "America/Godthab"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("India Standard Time", "Asia/Calcutta"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Manitoba Standard Time", "America/Winnipeg"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("Mountain Standard Time", "America/Denver"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Myanmar Standard Time", "Asia/Rangoon"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("Nepal Standard Time", "Asia/Katmandu"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("US Eastern Standard Time", "America/Indianapolis"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("UTC", "Etc/UTC"),
    ("UTC+12", "Etc/GMT-12"),
    ("UTC+13", "Etc/GMT-13"),
    ("UTC-02", "Etc/GMT+2"),
    ("UTC-08", "Etc/GMT+8"),
    ("UTC-09", "Etc/GMT+9"),
    ("UTC-11", "Etc/GMT+11"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Yukon Standard Time", "America/Whitehorse"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_windows_name_stands_for_a_zone_we_know() {
        for (windows, iana) in WINDOWS_ZONES {
            assert!(iana.parse::<Tz>().is_ok(), "{windows}: {iana}");
        }
    }

    #[test]
    fn zones_are_known_by_the_names_calendars_write() {
        assert_eq!(named("Europe/London"), Some(chrono_tz::Europe::London));
        assert_eq!(
            named("eastern standard time"),
            Some(chrono_tz::America::New_York)
        );
        assert_eq!(
            named("/mozilla.org/20070129_1/America/Argentina/Buenos_Aires"),
            Some(chrono_tz::America::Argentina::Buenos_Aires)
        );
        assert_eq!(named("Customized Time Zone"), None);
    }

    #[test]
    fn offsets_parse_with_their_sign() {
        let east = |s| FixedOffset::east_opt(s);
        assert_eq!(parse_offset("-0330"), east(-(3 * 3600 + 30 * 60)));
        assert_eq!(parse_offset("+0545"), east(5 * 3600 + 45 * 60));
        assert_eq!(parse_offset("+001520"), east(15 * 60 + 20));
        for bad in ["", "+5", "05:00", "+9900", "é00"] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_time_that_happens_twice_is_the_first_and_one_that_never_does_is_moved_on() {
        let zone = Zone::Named(chrono_tz::America::New_York);
        let read = |s: &str| zone.to_utc(parse_stamp(s).unwrap().0).unwrap().to_rfc3339();
        assert_eq!(read("20261101T013000"), "2026-11-01T05:30:00+00:00");
        assert_eq!(read("20260308T023000"), "2026-03-08T07:30:00+00:00");
    }
}
