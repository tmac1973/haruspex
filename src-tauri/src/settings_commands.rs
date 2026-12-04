//! Thin Tauri commands exposing [`haruspex_core::settings`] over typed IPC.

use haruspex_core::db::Database;
use haruspex_core::settings::{
    get_section_value, load_all_frontend, put_section_value, reset_frontend_defaults,
    SettingsSection, SettingsSnapshot,
};
use serde_json::Value;
use tauri::State;

#[tauri::command]
pub async fn settings_load_all(db: State<'_, Database>) -> Result<SettingsSnapshot, String> {
    db.run(load_all_frontend).await
}

#[tauri::command]
pub async fn settings_get_section(
    db: State<'_, Database>,
    section: SettingsSection,
) -> Result<Option<Value>, String> {
    if !section.is_frontend() {
        return Err(format!(
            "section '{}' is managed internally by Rust",
            section.as_str()
        ));
    }
    db.run(move |db| get_section_value(db, section)).await
}

#[tauri::command]
pub async fn settings_update_section(
    db: State<'_, Database>,
    section: SettingsSection,
    payload: Value,
) -> Result<(), String> {
    if !section.is_frontend() {
        return Err(format!(
            "section '{}' is managed internally by Rust",
            section.as_str()
        ));
    }
    if !payload.is_object() {
        return Err("settings section payload must be a JSON object".into());
    }
    db.run(move |db| put_section_value(db, section, &payload))
        .await
}

#[tauri::command]
pub async fn settings_reset_defaults(db: State<'_, Database>) -> Result<(), String> {
    db.run(reset_frontend_defaults).await
}
