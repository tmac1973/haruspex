//! SQLite persistence for the unified `app_settings` table.

use super::InstanceDb;
use rusqlite::params;

/// One raw row in `app_settings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettingsRow {
    pub section: String,
    pub schema_version: i64,
    pub payload: String,
    pub updated_at: i64,
}

impl InstanceDb {
    /// Highest `schema_version` present in `app_settings`, or `None` when empty.
    pub fn settings_max_schema_version(&self) -> Result<Option<i64>, String> {
        let conn = self.conn();
        conn.query_row("SELECT MAX(schema_version) FROM app_settings", [], |r| {
            r.get::<_, Option<i64>>(0)
        })
        .map_err(|e| format!("Failed to read app_settings schema version: {e}"))
    }

    /// Load every stored section row from `app_settings`.
    pub fn settings_load_all_rows(&self) -> Result<Vec<AppSettingsRow>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT section, schema_version, payload, updated_at \
                 FROM app_settings ORDER BY section ASC",
            )
            .map_err(|e| format!("Failed to prepare app_settings query: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AppSettingsRow {
                    section: r.get(0)?,
                    schema_version: r.get(1)?,
                    payload: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })
            .map_err(|e| format!("Failed to query app_settings: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("Failed to read app_settings row: {e}"))?);
        }
        Ok(out)
    }

    /// Load one section row by name.
    pub fn settings_get_row(&self, section: &str) -> Result<Option<AppSettingsRow>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT section, schema_version, payload, updated_at \
                 FROM app_settings WHERE section = ?1",
            )
            .map_err(|e| format!("Failed to prepare app_settings get: {e}"))?;
        let mut rows = stmt
            .query_map(params![section], |r| {
                Ok(AppSettingsRow {
                    section: r.get(0)?,
                    schema_version: r.get(1)?,
                    payload: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })
            .map_err(|e| format!("Failed to query app_settings section {section}: {e}"))?;
        match rows.next() {
            Some(row) => row
                .map(Some)
                .map_err(|e| format!("Failed to decode app_settings section {section}: {e}")),
            None => Ok(None),
        }
    }

    /// Upsert one section row atomically.
    pub fn settings_put_row(
        &self,
        section: &str,
        schema_version: i64,
        payload: &str,
        updated_at: i64,
    ) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO app_settings (section, schema_version, payload, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(section) DO UPDATE SET \
               schema_version = excluded.schema_version, \
               payload = excluded.payload, \
               updated_at = excluded.updated_at",
            params![section, schema_version, payload, updated_at],
        )
        .map_err(|e| format!("Failed to save app_settings section {section}: {e}"))?;
        Ok(())
    }

    /// Upsert multiple section rows inside a single SQLite transaction.
    pub fn settings_put_rows_tx(
        &self,
        rows: &[(String, i64, String)],
        updated_at: i64,
    ) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start app_settings transaction: {e}"))?;
        for (section, schema_version, payload) in rows {
            tx.execute(
                "INSERT INTO app_settings (section, schema_version, payload, updated_at) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(section) DO UPDATE SET \
                   schema_version = excluded.schema_version, \
                   payload = excluded.payload, \
                   updated_at = excluded.updated_at",
                params![section, schema_version, payload, updated_at],
            )
            .map_err(|e| format!("Failed to save app_settings section {section}: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("Failed to commit app_settings transaction: {e}"))?;
        Ok(())
    }

    /// Delete only the named sections (used when resetting frontend settings
    /// while preserving operational Rust sections like `instance_identity`,
    /// `owner_tls`, `owner_clients`, `background`, and `created_files`).
    pub fn settings_delete_sections(&self, sections: &[&str]) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start app_settings reset transaction: {e}"))?;
        for section in sections {
            tx.execute(
                "DELETE FROM app_settings WHERE section = ?1",
                params![section],
            )
            .map_err(|e| format!("Failed to delete app_settings section {section}: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("Failed to commit app_settings reset transaction: {e}"))?;
        Ok(())
    }
}
