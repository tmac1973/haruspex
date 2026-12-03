//! Unified versioned application settings stored in SQLite (`app_settings`).
//!
//! Replaces `localStorage` ↔ `webview-store.json` settings persistence and the
//! 5 standalone Rust JSON files (`background.json`, `owner-clients.json`,
//! `owner-tls.json`, `instance-id`, `created_files.json`) with a single
//! transactional SQLite table.

pub mod migrate;
pub mod sections;

use std::collections::BTreeMap;

use base64::Engine;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::db::Database;
use crate::time_util::now_ms;

pub use migrate::{migrate_legacy_files, MigrationReport};
pub use sections::{
    partition_legacy_app_settings, section_for_app_key, BackgroundPrefs, CreatedFilesRecord,
    InstanceIdentityRecord, OwnerTlsStored, SettingsSection, SettingsSnapshot,
    CURRENT_SCHEMA_VERSION,
};

/// Load all frontend-visible settings sections from SQLite.
pub fn load_all_frontend(db: &Database) -> Result<SettingsSnapshot, String> {
    let rows = db.settings_load_all_rows()?;
    let mut sections = BTreeMap::new();
    let mut schema_version = CURRENT_SCHEMA_VERSION;
    for row in rows {
        if let Some(sec) = SettingsSection::parse(&row.section) {
            if !sec.is_frontend() {
                continue;
            }
            if row.schema_version > schema_version {
                schema_version = row.schema_version;
            }
            match serde_json::from_str::<Value>(&row.payload) {
                Ok(val) => {
                    sections.insert(row.section, val);
                }
                Err(e) => {
                    log::warn!(
                        "[settings] ignoring corrupt JSON in section {}: {e}",
                        row.section
                    );
                }
            }
        }
    }
    Ok(SettingsSnapshot {
        schema_version,
        sections,
    })
}

/// Load a single section's raw JSON value.
pub fn get_section_value(db: &Database, section: SettingsSection) -> Result<Option<Value>, String> {
    let Some(row) = db.settings_get_row(section.as_str())? else {
        return Ok(None);
    };
    let val = serde_json::from_str::<Value>(&row.payload)
        .map_err(|e| format!("Corrupt JSON in settings section {}: {e}", section.as_str()))?;
    Ok(Some(val))
}

/// Save a single section's JSON value atomically at [`CURRENT_SCHEMA_VERSION`].
pub fn put_section_value(
    db: &Database,
    section: SettingsSection,
    payload: &Value,
) -> Result<(), String> {
    let text = serde_json::to_string(payload).map_err(|e| {
        format!(
            "Failed to serialize settings section {}: {e}",
            section.as_str()
        )
    })?;
    db.settings_put_row(section.as_str(), CURRENT_SCHEMA_VERSION, &text, now_ms())
}

/// Reset all 8 frontend-visible sections back to defaults while preserving
/// Rust operational sections (`background`, `owner_clients`, `owner_tls`,
/// `instance_identity`, `created_files`).
pub fn reset_frontend_defaults(db: &Database) -> Result<(), String> {
    let names: Vec<&str> = SettingsSection::FRONTEND_SECTIONS
        .iter()
        .map(|s| s.as_str())
        .collect();
    db.settings_delete_sections(&names)?;
    // Keep a v1 marker row so the legacy migrator will not re-import old
    // `webview-store.json` after a deliberate user reset.
    db.settings_put_row(
        SettingsSection::Ui.as_str(),
        CURRENT_SCHEMA_VERSION,
        "{}",
        now_ms(),
    )
}

/// Load a typed operational section, returning `None` if absent or unreadable.
pub fn load_typed<T: DeserializeOwned>(db: &Database, section: SettingsSection) -> Option<T> {
    let row = db.settings_get_row(section.as_str()).ok()??;
    serde_json::from_str::<T>(&row.payload).ok()
}

/// Save a typed operational section atomically.
pub fn save_typed<T: Serialize>(
    db: &Database,
    section: SettingsSection,
    value: &T,
) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|e| {
        format!(
            "Failed to serialize settings section {}: {e}",
            section.as_str()
        )
    })?;
    db.settings_put_row(section.as_str(), CURRENT_SCHEMA_VERSION, &text, now_ms())
}

/// Read the raw bytes stored in the `owner_tls` section (if any).
pub fn load_owner_tls_bytes(db: &Database) -> Option<Vec<u8>> {
    let stored: OwnerTlsStored = load_typed(db, SettingsSection::OwnerTls)?;
    base64::engine::general_purpose::STANDARD
        .decode(stored.raw_base64.as_bytes())
        .ok()
}

/// Store raw bytes (UTF-8 JSON on Unix, DPAPI-wrapped bytes on Windows) in the
/// `owner_tls` section.
pub fn save_owner_tls_bytes(db: &Database, bytes: &[u8]) -> Result<(), String> {
    let stored = OwnerTlsStored {
        raw_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    save_typed(db, SettingsSection::OwnerTls, &stored)
}
