//! `haruspex_services::dav::contact_book`, with its Tauri commands.

pub use haruspex_services::dav::contact_book::*;

use super::account::DavAccount;
use crate::proxy::ProxyConfig;

/// Every enabled contacts account's addresses, from memory when fetched in
/// the last few minutes.
#[tauri::command]
pub async fn dav_contact_addresses(
    accounts: Vec<DavAccount>,
    proxy: Option<ProxyConfig>,
) -> Result<ContactAddresses, String> {
    haruspex_services::dav::contact_book::dav_contact_addresses(accounts, proxy).await
}
