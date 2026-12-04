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
    is_desktop_only_setting_key, partition_legacy_app_settings, section_for_app_key,
    BackgroundPrefs, CreatedFilesRecord, InstanceIdentityRecord, OwnerTlsStored, SettingsSection,
    SettingsSnapshot, CURRENT_SCHEMA_VERSION,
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

/// Error returned when a remote HTTP client attempts a disallowed settings write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteSettingsError {
    Forbidden(String),
    BadRequest(String),
    Internal(String),
}

/// Recursively restore existing values wherever `incoming` contains a
/// `[REDACTED]` placeholder (from reading redacted sections over HTTP),
/// preventing round-trip writes from corrupting stored inline secrets or
/// proxy credentials (`http://user:pass@host`).
pub fn preserve_redacted_values(existing: Option<&Value>, incoming: &mut Value) -> bool {
    match incoming {
        Value::String(s) => {
            if s.contains("[REDACTED]") {
                if let Some(Value::String(orig)) = existing {
                    *s = orig.clone();
                    return true;
                }
                return false;
            }
            true
        }
        Value::Object(inc_map) => {
            let ex_map = existing.and_then(Value::as_object);
            for (k, v) in inc_map.iter_mut() {
                if !preserve_redacted_values(ex_map.and_then(|m| m.get(k)), v) {
                    return false;
                }
            }
            true
        }
        Value::Array(inc_arr) => {
            let ex_arr = existing.and_then(Value::as_array);
            for (idx, item) in inc_arr.iter_mut().enumerate() {
                if !preserve_redacted_values(ex_arr.and_then(|a| a.get(idx)), item) {
                    return false;
                }
            }
            true
        }
        _ => true,
    }
}

/// Merge and persist a settings section update received from a remote HTTP
/// client:
/// 1. Refuses non-frontend sections and `SettingsSection::Remote`.
/// 2. Refuses any attempt to modify a Desktop-only key (`ownerApi*`,
///    `sandboxNetAccess`, binary paths, etc.).
/// 3. Merges incoming keys into the stored section while restoring existing
///    values whenever `[REDACTED]` placeholders are echoed back.
pub fn put_section_value_remote(
    db: &Database,
    section: SettingsSection,
    incoming: &Value,
) -> Result<(), RemoteSettingsError> {
    if !section.is_frontend() || section == SettingsSection::Remote {
        return Err(RemoteSettingsError::Forbidden(format!(
            "Settings section '{}' cannot be modified remotely",
            section.as_str()
        )));
    }
    let Some(inc_obj) = incoming.as_object() else {
        return Err(RemoteSettingsError::BadRequest(
            "settings section payload must be a JSON object".into(),
        ));
    };

    let mut merged = get_section_value(db, section)
        .map_err(RemoteSettingsError::Internal)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    for (k, raw_v) in inc_obj {
        let mut v = raw_v.clone();
        if !preserve_redacted_values(merged.get(k), &mut v) {
            return Err(RemoteSettingsError::BadRequest(format!(
                "Setting '{k}' contains a [REDACTED] placeholder with no existing value"
            )));
        }
        if is_desktop_only_setting_key(k) {
            if merged.get(k) != Some(&v) {
                return Err(RemoteSettingsError::Forbidden(format!(
                    "Setting '{k}' can only be changed on the desktop host"
                )));
            }
            continue;
        }
        merged.insert(k.clone(), v);
    }

    put_section_value(db, section, &Value::Object(merged)).map_err(RemoteSettingsError::Internal)
}

/// Reset non-desktop-only frontend settings from a remote HTTP client,
/// preserving `SettingsSection::Remote` and every Desktop-only key.
pub fn reset_frontend_defaults_remote(db: &Database) -> Result<(), String> {
    for &section in SettingsSection::FRONTEND_SECTIONS {
        if section == SettingsSection::Remote {
            continue;
        }
        let existing = get_section_value(db, section)?
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let kept: serde_json::Map<String, Value> = existing
            .into_iter()
            .filter(|(k, _)| is_desktop_only_setting_key(k))
            .collect();
        if kept.is_empty() && section != SettingsSection::Ui {
            db.settings_delete_sections(&[section.as_str()])?;
        } else {
            put_section_value(db, section, &Value::Object(kept))?;
        }
    }
    Ok(())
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
