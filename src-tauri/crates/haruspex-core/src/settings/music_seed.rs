//! Settings → Music generation's single-backend fields from before the list
//! of music models, made into that list once at startup and then dropped
//! from the Media section, so nothing reads them again. The window seeds the
//! same list from the same fields (`src/lib/music/fields.ts`); doing it here
//! too covers a server or a windowless start that no window has loaded yet.

use serde_json::{json, Map, Value};

use crate::db::InstanceDb;
use crate::settings::sections::SettingsSection;
use crate::settings::{get_section_value, put_section_value};

/// Every old field's name (`LEGACY_MUSIC_FIELDS`).
const OLD_FIELDS: [&str; 6] = [
    "musicBackendKind",
    "musicToolchestBaseUrl",
    "musicToolchestApiKeyId",
    "musicToolchestModelId",
    "musicAceBaseUrl",
    "musicAceModel",
];

fn text(media: &Map<String, Value>, key: &str) -> String {
    media
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// The list the old fields describe: none for None, else the one entry
/// (`musicModelsFromFields`).
fn entries_of(media: &Map<String, Value>) -> Vec<Value> {
    let kind = text(media, "musicBackendKind");
    let ace = kind == "ace-server";
    if !ace && kind != "llama-toolchest" {
        return Vec::new();
    }
    let (url, model) = if ace {
        ("musicAceBaseUrl", "musicAceModel")
    } else {
        ("musicToolchestBaseUrl", "musicToolchestModelId")
    };
    let model = text(media, model);
    // `defaultMusicName`.
    let name = match (model.is_empty(), ace) {
        (false, _) => model.clone(),
        (true, true) => "ace-server".to_string(),
        (true, false) => "Music model".to_string(),
    };
    let key_id = if ace {
        Value::Null
    } else {
        media
            .get("musicToolchestApiKeyId")
            .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
            .cloned()
            .unwrap_or(Value::Null)
    };
    vec![json!({
        "id": "legacy",
        "name": name,
        "backend": kind,
        "url": text(media, url),
        "keyId": key_id,
        "model": model,
        "options": {},
        "caps": null,
        "capsAt": null,
        "renamed": false
    })]
}

/// Seed `musicModels` from the old fields when no list is saved, and drop
/// the old fields either way. Whether the section changed.
pub fn seed_music_models(db: &InstanceDb) -> Result<bool, String> {
    let Some(Value::Object(mut media)) = get_section_value(db, SettingsSection::Media)? else {
        return Ok(false);
    };
    if !OLD_FIELDS.iter().any(|k| media.contains_key(*k)) {
        return Ok(false);
    }
    if !media.get("musicModels").is_some_and(Value::is_array) {
        media.insert("musicModels".into(), Value::Array(entries_of(&media)));
    }
    for key in OLD_FIELDS {
        media.remove(key);
    }
    put_section_value(db, SettingsSection::Media, &Value::Object(media))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media_after(stored: Value) -> Value {
        let db = InstanceDb::open_in_memory();
        put_section_value(&db, SettingsSection::Media, &stored).unwrap();
        seed_music_models(&db).unwrap();
        get_section_value(&db, SettingsSection::Media)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn the_old_fields_become_one_music_model_and_are_dropped() {
        let media = media_after(json!({
            "musicBackendKind": "llama-toolchest",
            "musicToolchestBaseUrl": " http://box:3000 ",
            "musicToolchestApiKeyId": "k1",
            "musicToolchestModelId": "ace-gpu2",
            "musicAceBaseUrl": "http://box:8083",
            "musicDefaultDurationSec": 60
        }));
        assert_eq!(
            media,
            json!({
                "musicDefaultDurationSec": 60,
                "musicModels": [{
                    "id": "legacy", "name": "ace-gpu2", "backend": "llama-toolchest",
                    "url": "http://box:3000", "keyId": "k1", "model": "ace-gpu2",
                    "options": {}, "caps": null, "capsAt": null, "renamed": false
                }]
            })
        );
        let ace = media_after(json!({
            "musicBackendKind": "ace-server",
            "musicAceBaseUrl": "http://box:8083"
        }));
        assert_eq!(ace["musicModels"][0]["name"], "ace-server");
        assert_eq!(ace["musicModels"][0]["keyId"], Value::Null);
    }

    #[test]
    fn a_saved_list_is_kept_none_seeds_none_and_a_clean_section_is_left_alone() {
        let kept = media_after(json!({
            "musicBackendKind": "ace-server",
            "musicModels": [{ "id": "a" }]
        }));
        assert_eq!(kept, json!({ "musicModels": [{ "id": "a" }] }));
        let none = media_after(json!({ "musicBackendKind": "none" }));
        assert_eq!(none, json!({ "musicModels": [] }));

        let db = InstanceDb::open_in_memory();
        assert!(!seed_music_models(&db).unwrap());
        put_section_value(&db, SettingsSection::Media, &json!({ "musicModels": [] })).unwrap();
        assert!(!seed_music_models(&db).unwrap());
    }
}
