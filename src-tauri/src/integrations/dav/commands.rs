//! `haruspex_services::dav::commands`, with its Tauri commands.

pub use haruspex_services::dav::commands::*;

use super::account::DavAccount;
use crate::proxy::ProxyConfig;

/// Check an account's credentials and report what it can see.
///
/// Run from the settings form, so a wrong password is caught while the user is
/// still looking at the field that holds it rather than the first time the
/// model asks about their week.
///
/// Both protocols from one login, because that is how Nextcloud and Fastmail
/// actually work — and each is allowed to fail alone, because a calendar-only
/// server is just as ordinary.
#[tauri::command]
pub async fn dav_discover_collections(
    account: DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<DavCollections, String> {
    haruspex_services::dav::commands::dav_discover_collections(account, proxy).await
}

/// Events across every enabled account, in a window.
///
/// Fans out over accounts and their calendars. One account failing does not
/// fail the query — a user with a working personal calendar and a broken work
/// one should still get their personal events, with the failure named
/// alongside rather than swallowed.
#[tauri::command]
pub async fn dav_list_events(
    accounts: Vec<DavAccount>,
    start: Option<String>,
    end: Option<String>,
    calendar: Option<String>,
    time_zone: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<CalendarQueryResult, String> {
    haruspex_services::dav::commands::dav_list_events(
        accounts, start, end, calendar, time_zone, proxy,
    )
    .await
}

/// Events matching a free-text query.
///
/// A thin wrapper over the same fetch, filtered locally. CalDAV has a
/// `text-match` filter, but servers vary in which properties they will match
/// and several ignore it silently — a search that quietly returns nothing on
/// one server and works on another is worse than one that is consistently
/// honest, and the window is already bounded so the volume is small.
#[tauri::command]
pub async fn dav_search_events(
    accounts: Vec<DavAccount>,
    query: String,
    start: Option<String>,
    end: Option<String>,
    time_zone: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<CalendarQueryResult, String> {
    haruspex_services::dav::commands::dav_search_events(
        accounts, query, start, end, time_zone, proxy,
    )
    .await
}

/// Contacts matching a free-text query, across every enabled account.
///
/// Filtered here rather than by the server; `carddav.rs` explains why.
#[tauri::command]
pub async fn dav_search_contacts(
    accounts: Vec<DavAccount>,
    query: String,
    proxy: Option<ProxyConfig>,
) -> Result<ContactQueryResult, String> {
    haruspex_services::dav::commands::dav_search_contacts(accounts, query, proxy).await
}

/// One contact in full, by whatever the caller had to identify them with.
#[tauri::command]
pub async fn dav_get_contact(
    accounts: Vec<DavAccount>,
    identifier: String,
    proxy: Option<ProxyConfig>,
) -> Result<ContactQueryResult, String> {
    haruspex_services::dav::commands::dav_get_contact(accounts, identifier, proxy).await
}
