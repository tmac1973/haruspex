//! Tauri commands for calendars.
//!
//! Thin, like the MCP ones: resolve a client, fan out over the account's
//! calendars, hand back a flat list. The account list arrives from the frontend
//! rather than being read here, exactly as the email commands take theirs —
//! settings live in one place and the backend does not get a second copy to
//! disagree with.

use super::account::DavAccount;
use super::client::DavClient;
use super::discovery::{self, CalendarCollection};
use super::ical::{parse_events, CalendarEvent, EventSource};
use super::vcard::{Contact, ContactSource};
use super::{caldav, carddav, ics_feed, vcard};
use crate::proxy::ProxyConfig;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;

/// The most contacts a search hands back.
///
/// A search that matches half an address book has not answered the question,
/// and pouring three hundred cards into the context window makes the model
/// worse at the next one. The cap is stated in the result so the model can say
/// the list was cut rather than imply it was complete.
const MAX_CONTACT_RESULTS: usize = 25;

/// How far either side of now `calendar_list_events` looks when the caller
/// gives no window.
///
/// A week back and four weeks forward. Asking a model to compute dates before
/// it can ask a question is a step it gets wrong often enough to matter, and
/// "what's coming up" is the overwhelmingly common question — but a little
/// history makes "when did I last meet Sarah" answerable too.
const DEFAULT_PAST: i64 = 7;

const DEFAULT_FUTURE: i64 = 28;

/// An address book as the settings UI shows it after discovery.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAddressBook {
    pub url: String,
    pub name: String,
}

/// Everything one account turned out to serve.
///
/// Both lists and the failures together, rather than one or the other: an
/// account that serves calendars but not contacts is an ordinary, working
/// account, and failing the whole check because half of it is absent would
/// tell the user their server is broken when it is not.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DavCollections {
    pub calendars: Vec<DiscoveredCalendar>,
    pub address_books: Vec<DiscoveredAddressBook>,
    /// What did not answer, named. Shown only when the matching list is empty
    /// — a server with calendars and no contacts is not an error to report.
    pub problems: Vec<String>,
}

/// A calendar as the settings UI shows it after discovery.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredCalendar {
    pub url: String,
    pub name: String,
    pub color: Option<String>,
}

impl From<CalendarCollection> for DiscoveredCalendar {
    fn from(c: CalendarCollection) -> Self {
        Self {
            url: c.url,
            name: c.name,
            color: c.color,
        }
    }
}

/// Check an account's credentials and report what it can see.
///
/// Run from the settings form, so a wrong password is caught while the user is
/// still looking at the field that holds it rather than the first time the
/// model asks about their week.
///
/// Both protocols from one login, because that is how Nextcloud and Fastmail
/// actually work — and each is allowed to fail alone, because a calendar-only
/// server is just as ordinary.
pub async fn dav_discover_collections(
    account: DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<DavCollections, String> {
    if account.needs_oauth() {
        return Err(
            "Google needs its own sign-in, which a server account does not do. \
             Add Google Workspace in Settings → MCP servers, or add a calendar link."
                .into(),
        );
    }
    if account.is_link() {
        return check_link(&account, proxy.as_ref()).await;
    }
    if !account.has_credentials() {
        return Err("This account still needs an address, username and password.".into());
    }
    let account = account.resolved(proxy.as_ref()).await?;
    let client = DavClient::new(&account, proxy.as_ref())?;

    let mut problems = Vec::new();
    let calendars = match discover_calendar_names(&client, &account).await {
        Ok(found) => found,
        Err(e) => {
            problems.push(format!("Calendars: {e}"));
            Vec::new()
        }
    };
    let address_books = match discover_address_book_names(&client, &account).await {
        Ok(found) => found,
        Err(e) => {
            problems.push(format!("Contacts: {e}"));
            Vec::new()
        }
    };

    // Nothing at all is a failed check, and the reasons are what the user
    // needs: a wrong password fails both, and reporting it as "no collections
    // found" would send them looking at the wrong thing.
    if calendars.is_empty() && address_books.is_empty() {
        return Err(problems.join("\n"));
    }

    Ok(DavCollections {
        calendars,
        address_books,
        problems,
    })
}

/// The calendars an account can see, for the settings card.
async fn discover_calendar_names(
    client: &DavClient,
    account: &DavAccount,
) -> Result<Vec<DiscoveredCalendar>, String> {
    Ok(discovery::discover_calendars(client, account)
        .await?
        .into_iter()
        .map(DiscoveredCalendar::from)
        .collect())
}

/// The address books an account can see, for the settings card.
async fn discover_address_book_names(
    client: &DavClient,
    account: &DavAccount,
) -> Result<Vec<DiscoveredAddressBook>, String> {
    Ok(discovery::discover_address_books(client, account)
        .await?
        .into_iter()
        .map(|b| DiscoveredAddressBook {
            url: b.url,
            name: b.name,
        })
        .collect())
}

/// "Check" for a calendar link: fetch it once and name the calendar it holds.
async fn check_link(
    account: &DavAccount,
    proxy: Option<&ProxyConfig>,
) -> Result<DavCollections, String> {
    if !account.has_credentials() {
        return Err("Paste the calendar link first.".into());
    }
    let account = account.resolved(proxy).await?;
    let ics = ics_feed::fetch_feed(&account.password, proxy).await?;
    Ok(DavCollections {
        calendars: vec![DiscoveredCalendar {
            // Not the link: it is the secret, and the settings UI only shows names.
            url: String::new(),
            name: link_calendar_name(&account, &ics),
            color: None,
        }],
        address_books: Vec::new(),
        problems: Vec::new(),
    })
}

/// What a calendar link's events say they came from: the feed's own name, or
/// the account's label when the feed has none.
fn link_calendar_name(account: &DavAccount, ics: &str) -> String {
    ics_feed::feed_name(ics).unwrap_or_else(|| account.label.clone())
}

/// Events across every enabled account, in a window.
///
/// Fans out over accounts and their calendars. One account failing does not
/// fail the query — a user with a working personal calendar and a broken work
/// one should still get their personal events, with the failure named
/// alongside rather than swallowed.
pub async fn dav_list_events(
    accounts: Vec<DavAccount>,
    start: Option<String>,
    end: Option<String>,
    calendar: Option<String>,
    time_zone: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<CalendarQueryResult, String> {
    let local = resolve_zone(time_zone.as_deref());
    let (from, to) = window(start.as_deref(), end.as_deref(), local)?;

    let mut events = Vec::new();
    let mut problems = Vec::new();

    for account in accounts.iter().filter(|a| a.serves_calendars()) {
        match fetch_account(
            account,
            &from,
            &to,
            calendar.as_deref(),
            local,
            proxy.as_ref(),
            &mut problems,
        )
        .await
        {
            Ok(mut found) => events.append(&mut found),
            Err(e) => problems.push(format!("{}: {e}", account.label)),
        }
    }
    events.sort_by(|a, b| a.start.cmp(&b.start));
    Ok(CalendarQueryResult { events, problems })
}

/// Events matching a free-text query.
///
/// A thin wrapper over the same fetch, filtered locally. CalDAV has a
/// `text-match` filter, but servers vary in which properties they will match
/// and several ignore it silently — a search that quietly returns nothing on
/// one server and works on another is worse than one that is consistently
/// honest, and the window is already bounded so the volume is small.
pub async fn dav_search_events(
    accounts: Vec<DavAccount>,
    query: String,
    start: Option<String>,
    end: Option<String>,
    time_zone: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<CalendarQueryResult, String> {
    let mut result = dav_list_events(accounts, start, end, None, time_zone, proxy).await?;
    result.events.retain(|e| caldav::matches(e, &query));
    Ok(result)
}

/// Events plus whatever went wrong, rather than one or the other.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CalendarQueryResult {
    pub events: Vec<CalendarEvent>,
    /// Accounts and calendars that failed, named. The model relays these rather than
    /// reporting an empty calendar as though it were an empty week.
    pub problems: Vec<String>,
}

/// Contacts matching a free-text query, across every enabled account.
///
/// Filtered here rather than by the server; `carddav.rs` explains why.
pub async fn dav_search_contacts(
    accounts: Vec<DavAccount>,
    query: String,
    proxy: Option<ProxyConfig>,
) -> Result<ContactQueryResult, String> {
    let mut result = collect_contacts(&accounts, proxy.as_ref()).await;
    result.contacts.retain(|c| vcard::matches(c, &query));
    result.total_matched = result.contacts.len();
    result.contacts.truncate(MAX_CONTACT_RESULTS);
    Ok(result)
}

/// One contact in full, by whatever the caller had to identify them with.
pub async fn dav_get_contact(
    accounts: Vec<DavAccount>,
    identifier: String,
    proxy: Option<ProxyConfig>,
) -> Result<ContactQueryResult, String> {
    let mut result = collect_contacts(&accounts, proxy.as_ref()).await;
    result.contacts = carddav::find(&result.contacts, &identifier)
        .into_iter()
        .collect();
    result.total_matched = result.contacts.len();
    Ok(result)
}

/// Contacts plus whatever went wrong, rather than one or the other.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ContactQueryResult {
    pub contacts: Vec<Contact>,
    /// How many matched before the list was cut to a readable length, so the
    /// model can say "and 40 others" rather than imply it saw everyone.
    pub total_matched: usize,
    /// Accounts and address books that failed, named. Relayed rather than swallowed: an empty
    /// address book and an unreachable one are different answers.
    pub problems: Vec<String>,
}

/// Every contact every usable account can see.
pub(super) async fn collect_contacts(
    accounts: &[DavAccount],
    proxy: Option<&ProxyConfig>,
) -> ContactQueryResult {
    let mut contacts = Vec::new();
    let mut problems = Vec::new();

    for account in accounts.iter().filter(|a| a.serves_contacts()) {
        match fetch_account_contacts(account, proxy, &mut problems).await {
            Ok(mut found) => contacts.append(&mut found),
            Err(e) => problems.push(format!("{}: {e}", account.label)),
        }
    }
    ContactQueryResult {
        total_matched: contacts.len(),
        contacts,
        problems,
    }
}

/// How a calendar or address book that cannot be read is reported.
fn unreadable(account: &DavAccount, collection: &str, error: &str) -> String {
    format!("{}, {collection}: {error}", account.label)
}

/// One account's contacts. An address book that cannot be read is named in
/// `problems`; an account that cannot be is the error.
async fn fetch_account_contacts(
    account: &DavAccount,
    proxy: Option<&ProxyConfig>,
    problems: &mut Vec<String>,
) -> Result<Vec<Contact>, String> {
    let account = &account.resolved(proxy).await?;
    let client = DavClient::new(account, proxy)?;
    let books = discovery::discover_address_books(&client, account).await?;

    let mut contacts = Vec::new();
    for book in &books {
        let source = ContactSource {
            account_id: account.id.clone(),
            account_label: account.label.clone(),
            address_book: book.name.clone(),
        };
        // One unreadable address book does not fail the others, for the same
        // reason one unreadable calendar does not: a shared collection whose
        // permissions changed should cost that collection, not the answer.
        match carddav::fetch_contacts(&client, book, &source).await {
            Ok(mut found) => contacts.append(&mut found),
            Err(e) => problems.push(unreadable(account, &book.name, &e)),
        }
    }
    Ok(contacts)
}

/// One account's events. A calendar that cannot be read is named in
/// `problems`; an account that cannot be is the error.
async fn fetch_account(
    account: &DavAccount,
    from: &DateTime<Utc>,
    to: &DateTime<Utc>,
    calendar_filter: Option<&str>,
    local: Tz,
    proxy: Option<&ProxyConfig>,
    problems: &mut Vec<String>,
) -> Result<Vec<CalendarEvent>, String> {
    let account = &account.resolved(proxy).await?;
    if account.is_link() {
        return fetch_link(account, from, to, calendar_filter, local, proxy).await;
    }
    let client = DavClient::new(account, proxy)?;
    let calendars = discovery::discover_calendars(&client, account).await?;

    let mut events = Vec::new();
    for collection in calendars
        .iter()
        .filter(|c| matches_filter(c, calendar_filter))
    {
        let source = EventSource {
            account_id: account.id.clone(),
            account_label: account.label.clone(),
            calendar_name: collection.name.clone(),
        };
        // One unreachable calendar does not fail the others: a shared calendar
        // whose permissions changed is common, and it should cost that
        // calendar rather than the whole answer.
        match caldav::fetch_events(&client, collection, &source, *from, *to, local).await {
            Ok(mut found) => events.append(&mut found),
            Err(e) => problems.push(unreadable(account, &collection.name, &e)),
        }
    }
    Ok(events)
}

/// A calendar link's events in the window. The whole feed comes down in one
/// request — a feed has no query to narrow it — and `ical.rs` keeps what falls
/// inside the window, expanding recurrences as it does for CalDAV.
async fn fetch_link(
    account: &DavAccount,
    from: &DateTime<Utc>,
    to: &DateTime<Utc>,
    calendar_filter: Option<&str>,
    local: Tz,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<CalendarEvent>, String> {
    let ics = ics_feed::fetch_feed(&account.password, proxy).await?;
    let name = link_calendar_name(account, &ics);
    // The filter names a calendar the way a user would; a link has one, known
    // by its feed name or the label the user gave it.
    if !name_matches(&name, calendar_filter) && !name_matches(&account.label, calendar_filter) {
        return Ok(Vec::new());
    }
    let source = EventSource {
        account_id: account.id.clone(),
        account_label: account.label.clone(),
        calendar_name: name,
    };
    Ok(parse_events(&ics, &source, *from, *to, local))
}

/// Whether a calendar matches what the caller named.
///
/// Substring, case-insensitive: the model passes whatever the user said, and
/// "work" should find "Work Calendar".
fn matches_filter(calendar: &CalendarCollection, filter: Option<&str>) -> bool {
    name_matches(&calendar.name, filter)
}

fn name_matches(name: &str, filter: Option<&str>) -> bool {
    match filter.map(str::trim).filter(|f| !f.is_empty()) {
        None => true,
        Some(f) => name.to_lowercase().contains(&f.to_lowercase()),
    }
}

/// The window to query, defaulting around now. A plain date is a day in
/// `local`, the user's zone.
pub fn window(
    start: Option<&str>,
    end: Option<&str>,
    local: Tz,
) -> Result<(DateTime<Utc>, DateTime<Utc>), String> {
    let now = Utc::now();
    let from = match start {
        Some(s) => parse_boundary(s, local)?,
        None => now - Duration::days(DEFAULT_PAST),
    };
    let to = match end {
        Some(s) => parse_boundary(s, local)?,
        None => now + Duration::days(DEFAULT_FUTURE),
    };
    if to <= from {
        return Err("the end of the range must be after its start".into());
    }
    Ok((from, to))
}

/// Accept both what a model naturally writes and what a machine emits.
///
/// A model asked for "next Tuesday" produces `2026-09-15`; code produces a full
/// RFC 3339 timestamp. Refusing the first would push date arithmetic back onto
/// the model, which is what the defaults exist to avoid.
fn parse_boundary(value: &str, local: Tz) -> Result<DateTime<Utc>, String> {
    let value = value.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return super::ical_zone::start_of_day(date, local)
            .ok_or_else(|| format!("'{value}' is out of range."));
    }
    Err(format!(
        "'{value}' is not a date. Use YYYY-MM-DD or a full timestamp."
    ))
}

/// The zone to present times in.
///
/// Passed from the frontend, which knows the browser's zone, rather than read
/// from the process environment — a Tauri backend's `TZ` is whatever launched
/// it, which on a desktop is frequently not what the user's clock shows.
///
/// A turn with no window has nobody to ask, so it uses this computer's zone,
/// as the "Current local date" in its prompt does.
fn resolve_zone(name: Option<&str>) -> Tz {
    zone_or_computers(name, std::env::var("TZ").ok().as_deref(), || {
        iana_time_zone::get_timezone().ok()
    })
}

/// `name`, else `TZ`, else the system's zone, else UTC: the first that names
/// a zone.
fn zone_or_computers(
    name: Option<&str>,
    tz: Option<&str>,
    system: impl FnOnce() -> Option<String>,
) -> Tz {
    let parse = |n: &str| n.trim_start_matches(':').parse().ok();
    name.and_then(parse)
        .or_else(|| tz.and_then(parse))
        .or_else(|| system().as_deref().and_then(parse))
        .unwrap_or(chrono_tz::UTC)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(name: &str) -> CalendarCollection {
        CalendarCollection {
            url: format!("https://x.test/{name}/"),
            name: name.into(),
            ctag: None,
            color: None,
        }
    }

    #[test]
    fn the_default_window_reaches_backwards_as_well_as_forwards() {
        // "What's coming up" is the common question, but "when did I last meet
        // Sarah" should be answerable without the model computing dates.
        let (from, to) = window(None, None, chrono_tz::UTC).unwrap();
        let now = Utc::now();
        assert!(from < now, "the window starts in the past");
        assert!(to > now + Duration::days(20), "and reaches well ahead");
    }

    #[test]
    fn a_plain_date_is_accepted_because_that_is_what_a_model_writes() {
        // A day where the user is: Thursday evening in New York is already
        // Friday in UTC.
        let new_york = chrono_tz::America::New_York;
        let (from, to) = window(Some("2026-09-07"), Some("2026-09-08"), new_york).unwrap();
        assert_eq!(from.to_rfc3339(), "2026-09-07T04:00:00+00:00");
        assert_eq!(to.to_rfc3339(), "2026-09-08T04:00:00+00:00");
    }

    #[test]
    fn a_full_timestamp_is_accepted_too() {
        let (from, _) = window(
            Some("2026-09-07T09:30:00Z"),
            Some("2026-09-08"),
            chrono_tz::UTC,
        )
        .unwrap();
        assert_eq!(from.to_rfc3339(), "2026-09-07T09:30:00+00:00");
    }

    #[test]
    fn an_unparseable_date_says_what_it_wanted() {
        let err = window(Some("next tuesday"), None, chrono_tz::UTC).unwrap_err();
        assert!(err.contains("YYYY-MM-DD"), "got {err}");
    }

    #[test]
    fn a_backwards_range_is_refused_rather_than_silently_empty() {
        // Returning nothing would read as "you have no events that week".
        let err = window(Some("2026-09-08"), Some("2026-09-07"), chrono_tz::UTC).unwrap_err();
        assert!(err.contains("after its start"), "got {err}");
    }

    #[test]
    fn a_calendar_filter_matches_the_way_a_user_would_say_it() {
        assert!(matches_filter(&collection("Work Calendar"), Some("work")));
        assert!(matches_filter(&collection("Work Calendar"), Some("WORK")));
        assert!(!matches_filter(&collection("Personal"), Some("work")));
    }

    #[test]
    fn no_filter_means_every_calendar() {
        assert!(matches_filter(&collection("Anything"), None));
        assert!(matches_filter(&collection("Anything"), Some("   ")));
    }

    #[test]
    fn a_zone_nobody_named_is_the_computers() {
        // A wrong zone shifts times; a failed query answers nothing.
        let london = chrono_tz::Europe::London;
        let paris = || Some("Europe/Paris".to_string());
        let zone = |name, tz| zone_or_computers(name, tz, paris);
        assert_eq!(zone(Some("Europe/London"), Some("Asia/Tokyo")), london);
        assert_eq!(zone(None, Some("Europe/London")), london);
        assert_eq!(zone(Some("Mars/Olympus"), Some(":Europe/London")), london);
        assert_eq!(zone(None, None), chrono_tz::Europe::Paris);
        assert_eq!(zone(None, Some("")), chrono_tz::Europe::Paris);
        assert_eq!(zone_or_computers(None, None, || None), chrono_tz::UTC);
    }

    use axum::http::StatusCode;

    /// Serve `answer(method, path, body)` on loopback; its base URL.
    async fn serve(
        answer: impl Fn(&str, &str, &str) -> (u16, String) + Clone + Send + Sync + 'static,
    ) -> String {
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, body: String| {
                let (code, text) = answer(method.as_str(), uri.path(), &body);
                async move { (StatusCode::from_u16(code).unwrap(), text) }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    fn account(address: &str, calendar_url: Option<String>) -> DavAccount {
        serde_json::from_value(serde_json::json!({
            "id": "a", "label": "Work", "enabled": true, "address": address,
            "username": "u", "password": "test", "calendarUrl": calendar_url
        }))
        .unwrap()
    }

    fn multistatus(entries: &[(&str, &str)]) -> (u16, String) {
        let entries: String = entries
            .iter()
            .map(|(href, prop)| {
                format!(
                    "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{prop}</d:prop>\
                     </d:propstat></d:response>"
                )
            })
            .collect();
        (
            207,
            format!(
                r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="urn:ietf:params:xml:ns:carddav">{entries}</d:multistatus>"#
            ),
        )
    }

    const EVENT: &str = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:1\nSUMMARY:Standup\n\
         DTSTART:20260907T140000Z\nEND:VEVENT\nEND:VCALENDAR\n";
    const CARD: &str = "BEGIN:VCARD\nUID:c1\nFN:Ann Lee\nEND:VCARD\n";

    /// A server with two calendars and two address books, of which "Broken"
    /// answers 503. `home` starts the paths discovery gives.
    fn server(home: String) -> impl Fn(&str, &str, &str) -> (u16, String) + Clone {
        move |method, path, body| {
            match (method, path) {
            ("REPORT", "/cal/team/") => multistatus(&[(
                "/cal/team/1.ics",
                &format!("<c:calendar-data>{EVENT}</c:calendar-data>"),
            )]),
            ("REPORT", "/card/people/") => multistatus(&[(
                "/card/people/1.vcf",
                &format!("<a:address-data>{CARD}</a:address-data>"),
            )]),
            (_, "/cal/") => multistatus(&[
                (
                    "/cal/team/",
                    "<d:displayname>Team</d:displayname><d:resourcetype><c:calendar/></d:resourcetype>",
                ),
                (
                    "/cal/broken/",
                    "<d:displayname>Broken</d:displayname><d:resourcetype><c:calendar/></d:resourcetype>",
                ),
            ]),
            (_, "/card/") => multistatus(&[
                (
                    "/card/people/",
                    "<d:displayname>People</d:displayname><d:resourcetype><a:addressbook/></d:resourcetype>",
                ),
                (
                    "/card/broken/",
                    "<d:displayname>Broken</d:displayname><d:resourcetype><a:addressbook/></d:resourcetype>",
                ),
            ]),
            (_, "/cal/broken/" | "/card/broken/") => (503, "busy".into()),
            _ if body.contains("calendar-home-set") => multistatus(&[(
                "/me/",
                &format!("<c:calendar-home-set><d:href>{home}/cal/</d:href></c:calendar-home-set>"),
            )]),
            _ if body.contains("addressbook-home-set") => multistatus(&[(
                "/me/",
                &format!(
                    "<a:addressbook-home-set><d:href>{home}/card/</d:href></a:addressbook-home-set>"
                ),
            )]),
            _ => multistatus(&[(
                "/",
                "<d:current-user-principal><d:href>/me/</d:href></d:current-user-principal>",
            )]),
        }
        }
    }

    async fn day(account: DavAccount) -> CalendarQueryResult {
        dav_list_events(
            vec![account],
            Some("2026-09-07".into()),
            Some("2026-09-08".into()),
            None,
            Some("UTC".into()),
            None,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_calendar_that_cannot_be_read_is_named_beside_the_others_events() {
        let base = serve(server(String::new())).await;
        let result = day(account(&base, None)).await;
        assert_eq!(result.events.len(), 1);
        assert_eq!(result.problems.len(), 1, "{:?}", result.problems);
        assert!(
            result.problems[0].starts_with("Work, Broken: "),
            "{:?}",
            result.problems
        );
        assert!(result.problems[0].contains("503"), "{:?}", result.problems);
    }

    #[tokio::test]
    async fn an_address_book_that_cannot_be_read_is_named_beside_the_others_contacts() {
        let base = serve(server(String::new())).await;
        let result = dav_search_contacts(vec![account(&base, None)], "ann".into(), None)
            .await
            .unwrap();
        assert_eq!(result.contacts.len(), 1);
        assert_eq!(result.problems.len(), 1, "{:?}", result.problems);
        assert!(
            result.problems[0].starts_with("Work, Broken: "),
            "{:?}",
            result.problems
        );
    }

    #[tokio::test]
    async fn an_answer_cut_short_is_not_an_empty_calendar() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 2048]).await;
            let cut = b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 500\r\n\r\n<d:multi";
            socket.write_all(cut).await.unwrap();
        });
        let client = DavClient::new(&account(&base, None), None).unwrap();
        assert!(client.report(&base, "1", "").await.is_err());
    }

    /// `base`, by another name for the same computer, so it is another host.
    fn other_host(base: &str) -> String {
        base.replace("127.0.0.1", "localhost")
    }

    #[tokio::test]
    async fn a_calendar_url_on_another_host_is_read_there() {
        let calendars = other_host(&serve(server(String::new())).await);
        let mail = serve(|_, _, _| (404, String::new())).await;
        let result = day(account(&mail, Some(format!("{calendars}/cal/")))).await;
        assert_eq!(result.events.len(), 1, "{:?}", result.problems);
    }

    #[tokio::test]
    async fn a_home_on_another_server_is_read_there_when_it_may_be() {
        // Another port of the host the user typed.
        let calendars = serve(server(String::new())).await;
        let front = serve(server(calendars.clone())).await;
        let result = day(account(&front, None)).await;
        assert_eq!(result.events.len(), 1, "{:?}", result.problems);

        // Another host, named without HTTPS: refused before anything is sent.
        let (asked, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let other = serve(move |_, path, _| {
            let _ = asked.send(path.to_string());
            (404, String::new())
        })
        .await;
        let front = serve(server(other_host(&other))).await;
        let result = day(account(&front, None)).await;
        assert!(result.events.is_empty());
        assert!(
            result.problems[0].contains("localhost is not the server you entered"),
            "{:?}",
            result.problems
        );
        assert!(requests.try_recv().is_err(), "the other host was asked");
    }
}
