//! Thin Tauri commands exposing [`haruspex_core::settings`] over typed IPC.

use haruspex_core::db::InstanceDb;
use haruspex_core::generation_spend::{self, GenerationSpend, SpendKind};
use haruspex_core::settings::{
    get_section_value, load_all_frontend, put_section_value, reset_frontend_defaults,
    SettingsSection, SettingsSnapshot,
};
use serde_json::Value;
use tauri::State;

#[tauri::command]
pub async fn settings_load_all(db: State<'_, InstanceDb>) -> Result<SettingsSnapshot, String> {
    db.run(load_all_frontend).await
}

#[tauri::command]
pub async fn settings_get_section(
    db: State<'_, InstanceDb>,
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
    db: State<'_, InstanceDb>,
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
pub async fn settings_reset_defaults(db: State<'_, InstanceDb>) -> Result<(), String> {
    db.run(reset_frontend_defaults).await
}

/// What pictures and clips on OpenRouter have cost since the count began.
#[tauri::command]
pub async fn generation_spend_get(db: State<'_, InstanceDb>) -> Result<GenerationSpend, String> {
    db.run(|db| Ok(generation_spend::spend(db))).await
}

/// Add `made` pictures or clips that cost `usd` together to the count.
#[tauri::command]
pub async fn generation_spend_record(
    db: State<'_, InstanceDb>,
    what: SpendKind,
    made: u32,
    usd: Option<f64>,
) -> Result<GenerationSpend, String> {
    db.run(move |db| Ok(generation_spend::record(db, what, made, usd)))
        .await
}

/// Add the count the window kept before the count lived in core.
#[tauri::command]
pub async fn generation_spend_adopt(
    db: State<'_, InstanceDb>,
    spend: GenerationSpend,
) -> Result<GenerationSpend, String> {
    db.run(move |db| Ok(generation_spend::adopt(db, &spend)))
        .await
}

/// Start the count again from now.
#[tauri::command]
pub async fn generation_spend_reset(db: State<'_, InstanceDb>) -> Result<GenerationSpend, String> {
    db.run(|db| Ok(generation_spend::reset(db))).await
}
