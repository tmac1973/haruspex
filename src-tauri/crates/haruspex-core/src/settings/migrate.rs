//! One-way, idempotent startup migration from `0.2.x` `webview-store.json` +
//! standalone Rust JSON files into SQLite `app_settings`, with timestamped
//! `.pre-v03.<unix-ts>.bak` backups.

use std::path::{Path, PathBuf};

use base64::Engine;
use log::{info, warn};
use serde_json::{Map, Value};

use crate::db::InstanceDb;
use crate::file_util::copy_file;
use crate::settings::sections::{
    partition_legacy_app_settings, BackgroundPrefs, CreatedFilesRecord, InstanceIdentityRecord,
    OwnerTlsStored, SettingsSection, CURRENT_SCHEMA_VERSION,
};
use crate::time_util::{now_ms, now_secs};

const WEBVIEW_STORE_FILE: &str = "webview-store.json";
const BACKGROUND_FILE: &str = "background.json";
const OWNER_CLIENTS_FILE: &str = "owner-clients.json";
const OWNER_TLS_FILE: &str = "owner-tls.json";
const INSTANCE_ID_FILE: &str = "instance-id";
const CREATED_FILES_FILE: &str = "created_files.json";

/// Summary returned by [`migrate_legacy_files`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// True when `app_settings` was already at `CURRENT_SCHEMA_VERSION` and no
    /// migration work was needed.
    pub already_migrated: bool,
    /// Section names written to `app_settings`.
    pub migrated_sections: Vec<String>,
    /// Backup files created (`<file>.pre-v03.<ts>.bak`).
    pub backups_created: Vec<PathBuf>,
}

/// Migrate `0.2.x` legacy settings files under `data_dir` into `db`'s
/// `app_settings` table inside a single atomic SQLite transaction.
///
/// Idempotent: if `app_settings` already has a row at `schema_version >=
/// CURRENT_SCHEMA_VERSION`, this returns immediately without touching disk.
pub fn migrate_legacy_files(data_dir: &Path, db: &InstanceDb) -> Result<MigrationReport, String> {
    if let Some(ver) = db.settings_max_schema_version()? {
        if ver >= CURRENT_SCHEMA_VERSION {
            return Ok(MigrationReport {
                already_migrated: true,
                ..Default::default()
            });
        }
    }

    let ts = now_secs();
    let updated_at = now_ms();
    let mut rows: Vec<(String, i64, String)> = Vec::new();
    let mut backups: Vec<PathBuf> = Vec::new();

    // 1. webview-store.json -> 8 frontend domain sections
    let webview_path = data_dir.join(WEBVIEW_STORE_FILE);
    if webview_path.is_file() {
        if let Some(bak) = backup_file(&webview_path, ts) {
            backups.push(bak);
        }
        if let Some(flat) = read_webview_settings_object(&webview_path) {
            for (section, map) in partition_legacy_app_settings(&flat) {
                let payload = serde_json::to_string(&Value::Object(map)).map_err(|e| {
                    format!("Failed to serialize section {}: {e}", section.as_str())
                })?;
                rows.push((
                    section.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
        }
    }

    // 2. background.json -> background section
    let bg_path = data_dir.join(BACKGROUND_FILE);
    if bg_path.is_file() {
        if let Some(bak) = backup_file(&bg_path, ts) {
            backups.push(bak);
        }
        match std::fs::read_to_string(&bg_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BackgroundPrefs>(&s).ok())
        {
            Some(prefs) => {
                let payload = serde_json::to_string(&prefs)
                    .map_err(|e| format!("Failed to serialize background prefs: {e}"))?;
                rows.push((
                    SettingsSection::Background.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
            None => warn!(
                "[settings] ignoring corrupt legacy {}; using defaults",
                bg_path.display()
            ),
        }
    }

    // 3. owner-clients.json -> owner_clients section
    let clients_path = data_dir.join(OWNER_CLIENTS_FILE);
    if clients_path.is_file() {
        if let Some(bak) = backup_file(&clients_path, ts) {
            backups.push(bak);
        }
        match std::fs::read_to_string(&clients_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        {
            Some(val) => {
                let payload = serde_json::to_string(&val)
                    .map_err(|e| format!("Failed to serialize owner_clients: {e}"))?;
                rows.push((
                    SettingsSection::OwnerClients.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
            None => warn!(
                "[settings] ignoring corrupt legacy {}; using defaults",
                clients_path.display()
            ),
        }
    }

    // 4. owner-tls.json -> owner_tls section (preserves raw bytes incl. Windows DPAPI)
    let tls_path = data_dir.join(OWNER_TLS_FILE);
    if tls_path.is_file() {
        if let Some(bak) = backup_file(&tls_path, ts) {
            backups.push(bak);
        }
        match std::fs::read(&tls_path) {
            Ok(bytes) if !bytes.is_empty() => {
                let stored = OwnerTlsStored {
                    raw_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                };
                let payload = serde_json::to_string(&stored)
                    .map_err(|e| format!("Failed to serialize owner_tls: {e}"))?;
                rows.push((
                    SettingsSection::OwnerTls.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
            Ok(_) => {}
            Err(e) => warn!(
                "[settings] could not read legacy {}: {e}",
                tls_path.display()
            ),
        }
    }

    // 5. instance-id -> instance_identity section
    let id_path = data_dir.join(INSTANCE_ID_FILE);
    if id_path.is_file() {
        if let Some(bak) = backup_file(&id_path, ts) {
            backups.push(bak);
        }
        match std::fs::read_to_string(&id_path)
            .ok()
            .and_then(|s| uuid::Uuid::parse_str(s.trim()).ok())
        {
            Some(id) => {
                let rec = InstanceIdentityRecord { id: id.to_string() };
                let payload = serde_json::to_string(&rec)
                    .map_err(|e| format!("Failed to serialize instance_identity: {e}"))?;
                rows.push((
                    SettingsSection::InstanceIdentity.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
            None => warn!(
                "[settings] ignoring invalid legacy {}; a new id will be generated",
                id_path.display()
            ),
        }
    }

    // 6. created_files.json -> created_files section
    let created_path = data_dir.join(CREATED_FILES_FILE);
    if created_path.is_file() {
        if let Some(bak) = backup_file(&created_path, ts) {
            backups.push(bak);
        }
        match std::fs::read_to_string(&created_path).ok().and_then(|s| {
            serde_json::from_str::<
                std::collections::HashMap<String, std::collections::HashMap<String, String>>,
            >(&s)
            .ok()
        }) {
            Some(scopes) => {
                let rec = CreatedFilesRecord { scopes };
                let payload = serde_json::to_string(&rec)
                    .map_err(|e| format!("Failed to serialize created_files: {e}"))?;
                rows.push((
                    SettingsSection::CreatedFiles.as_str().to_string(),
                    CURRENT_SCHEMA_VERSION,
                    payload,
                ));
            }
            None => warn!(
                "[settings] ignoring corrupt legacy {}; starting empty",
                created_path.display()
            ),
        }
    }

    // Ensure at least one row exists at CURRENT_SCHEMA_VERSION so fresh installs
    // also record completion and skip re-scanning on subsequent launches.
    if rows.is_empty() {
        rows.push((
            SettingsSection::Ui.as_str().to_string(),
            CURRENT_SCHEMA_VERSION,
            "{}".to_string(),
        ));
    }

    let migrated_sections: Vec<String> = rows.iter().map(|(s, _, _)| s.clone()).collect();
    db.settings_put_rows_tx(&rows, updated_at)?;

    info!(
        "[settings] migrated {} section(s) to SQLite app_settings v{} ({} backup(s))",
        migrated_sections.len(),
        CURRENT_SCHEMA_VERSION,
        backups.len()
    );

    Ok(MigrationReport {
        already_migrated: false,
        migrated_sections,
        backups_created: backups,
    })
}

fn backup_file(src: &Path, unix_ts: i64) -> Option<PathBuf> {
    let name = src.file_name()?.to_string_lossy();
    let dst = src.with_file_name(format!("{name}.pre-v03.{unix_ts}.bak"));
    match copy_file(src, &dst) {
        Ok(()) => Some(dst),
        Err(e) => {
            warn!(
                "[settings] could not back up {} to {}: {e}",
                src.display(),
                dst.display()
            );
            None
        }
    }
}

fn read_webview_settings_object(path: &Path) -> Option<Map<String, Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warn!("[settings] could not read {}: {e}", path.display());
            return None;
        }
    };
    let root: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            warn!("[settings] ignoring corrupt legacy {}: {e}", path.display());
            return None;
        }
    };
    let raw_settings = root
        .get("items")
        .and_then(|items| items.get("haruspex-settings"))
        .and_then(Value::as_str)?;
    match serde_json::from_str::<Value>(raw_settings) {
        Ok(Value::Object(map)) => Some(map),
        Ok(_) => {
            warn!("[settings] legacy haruspex-settings was not a JSON object; using defaults");
            None
        }
        Err(e) => {
            warn!("[settings] ignoring corrupt legacy haruspex-settings JSON: {e}");
            None
        }
    }
}
