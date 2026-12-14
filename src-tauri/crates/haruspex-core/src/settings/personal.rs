//! Each user's own settings (#1782).
//!
//! Most settings are the instance's: models, backends, remote access, API
//! keys, proxies, cameras, the sandbox. [`PERSONAL_KEYS`] are each user's:
//! how the app looks, their prompts and step limits, which skills and Code
//! helpers are on, memory, their voice. A server user keeps theirs in the
//! `app_settings` of their own file, in the same sections, and may change
//! them without the Settings scope. A personal key they never set reads the
//! instance's value, so an admin's choice is the house default.
//!
//! On the desktop, and on a server with no users, a user's file is the
//! instance's, so every read and write here is the plain one.

use serde_json::{Map, Value};

use super::{
    get_section_value, load_all_frontend, put_section_value, put_section_value_admin,
    section_for_app_key, RemoteSettingsError, SettingsSection, SettingsSnapshot,
};
use crate::db::{InstanceDb, UserDb};

/// The settings each user has their own of. Every other key is the
/// instance's. `src/lib/stores/settings/sqliteSync.ts` keeps the same list.
pub const PERSONAL_KEYS: &[&str] = &[
    // ui
    "responseFormat",
    "includeImages",
    "theme",
    "accentColor",
    "uiScale",
    "dismissedStartupNotice",
    "legacyModelNoticeDismissed",
    "leanNoticeShown",
    "homeTab",
    "homeSeeded",
    "notebooksTab",
    "notebooks",
    "chatMaxIterations",
    "chatMaxIterationsEnabled",
    "stepLimitsMigrated",
    "chatDefaultWorkingDir",
    "chatSidebarWidth",
    "jobsSidebarWidth",
    // inference
    "customSystemPrompt",
    "thinkingEnabled",
    "reasoningEffort",
    "reasoningEffortDefaulted",
    // integrations
    "memoryEnabled",
    "memoryConfirmWrites",
    // media
    "ttsVoice",
    "audioOutputDevice",
    "audioInputDevice",
    // code
    "codeCustomSystemPrompt",
    "skills",
    "codeHelpers",
    "codeMaxIterations",
    "codeMaxIterationsEnabled",
    "codeLastRoot",
    "codeLastWslDistro",
    "codeNewWorktree",
    "codeSidebarWidth",
    "codeSidebarOpen",
];

/// Parts of a personal key that belong to the instance: `skills.extraDirs`
/// names folders on the server to read skills from. Every user reads the
/// instance's, and only an admin changes it.
const ADMIN_PARTS: &[(&str, &str)] = &[("skills", "extraDirs")];

/// The personal keys an admin's choice is also the house default of: a user
/// who never set one reads the last value an admin gave it. The rest (their
/// prompts, folders, notebooks, skills, devices, notices seen, sidebar
/// widths) are one person's and never reach anyone else.
const HOUSE_DEFAULTS: &[&str] = &[
    "responseFormat",
    "includeImages",
    "theme",
    "accentColor",
    "uiScale",
    "homeTab",
    "notebooksTab",
    "chatMaxIterations",
    "chatMaxIterationsEnabled",
    "thinkingEnabled",
    "reasoningEffort",
    "memoryEnabled",
    "memoryConfirmWrites",
    "ttsVoice",
    "codeHelpers",
    "codeMaxIterations",
    "codeMaxIterationsEnabled",
    "codeNewWorktree",
];

/// Whether `key` is one each user has their own of.
pub fn is_personal_key(key: &str) -> bool {
    PERSONAL_KEYS.contains(&key)
}

/// `section` as `user` sees it: the instance's, with their own personal
/// keys laid over it.
pub fn get_section_value_for(
    instance: &InstanceDb,
    user: &UserDb,
    section: SettingsSection,
) -> Result<Option<Value>, String> {
    let base = get_section_value(instance, section)?;
    if user.same_file_as(instance) {
        return Ok(base);
    }
    let own = get_section_value(&user.settings_file(), section)?;
    Ok(overlay(base, own))
}

/// `base` with `own`'s personal keys laid over it, and the instance's
/// [`ADMIN_PARTS`] put back in them.
fn overlay(base: Option<Value>, own: Option<Value>) -> Option<Value> {
    let Some(Value::Object(own)) = own else {
        return base;
    };
    let mut merged = match base {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    for (key, mut value) in own {
        if is_personal_key(&key) {
            keep_admin_parts(&key, &mut value, merged.get(&key));
            merged.insert(key, value);
        }
    }
    Some(Value::Object(merged))
}

/// One setting as `user` sees it.
pub fn value_for(instance: &InstanceDb, user: &UserDb, key: &str) -> Option<Value> {
    get_section_value_for(instance, user, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// Every frontend section as `user` sees it.
pub fn load_all_frontend_for(
    instance: &InstanceDb,
    user: &UserDb,
) -> Result<SettingsSnapshot, String> {
    let mut snapshot = load_all_frontend(instance)?;
    if user.same_file_as(instance) {
        return Ok(snapshot);
    }
    for &section in SettingsSection::FRONTEND_SECTIONS {
        let own = get_section_value(&user.settings_file(), section)?;
        if own.is_none() {
            continue;
        }
        let base = snapshot.sections.remove(section.as_str());
        if let Some(merged) = overlay(base, own) {
            snapshot
                .sections
                .insert(section.as_str().to_string(), merged);
        }
    }
    Ok(snapshot)
}

/// Keep `incoming`'s personal keys in `section` as `user`'s own; every other
/// key is left out, and so are the [`ADMIN_PARTS`], which are the
/// instance's. A key the user never set that `incoming` gives the
/// instance's value stays unset, so it keeps following the instance.
pub fn put_personal_keys(
    instance: &InstanceDb,
    user: &UserDb,
    section: SettingsSection,
    incoming: &Value,
) -> Result<(), RemoteSettingsError> {
    if !section.is_frontend() {
        return Err(RemoteSettingsError::Forbidden(format!(
            "Settings section '{}' cannot be modified remotely",
            section.as_str()
        )));
    }
    let Some(incoming) = incoming.as_object() else {
        return Err(RemoteSettingsError::BadRequest(
            "settings section payload must be a JSON object".into(),
        ));
    };
    let internal = RemoteSettingsError::Internal;
    let file = user.settings_file();
    let mut own = get_section_value(&file, section)
        .map_err(internal)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let base = if user.same_file_as(instance) {
        Map::new()
    } else {
        get_section_value(instance, section)
            .map_err(internal)?
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    };
    for (key, value) in incoming {
        if !is_personal_key(key) || section_for_app_key(key) != section {
            continue;
        }
        let mut value = value.clone();
        keep_admin_parts(key, &mut value, None);
        let mut shared = base.get(key).cloned();
        if let Some(shared) = shared.as_mut() {
            keep_admin_parts(key, shared, None);
        }
        if !own.contains_key(key) && shared.as_ref() == Some(&value) {
            continue;
        }
        own.insert(key.clone(), value);
    }
    put_section_value(&file, section, &Value::Object(own)).map_err(internal)
}

/// An admin's change on a server where each user has their own file: the
/// instance's keys go to the instance, their personal keys to their own,
/// and the [`HOUSE_DEFAULTS`] and [`ADMIN_PARTS`] to both.
pub fn put_section_value_split(
    instance: &InstanceDb,
    user: &UserDb,
    section: SettingsSection,
    incoming: &Value,
) -> Result<(), RemoteSettingsError> {
    if user.same_file_as(instance) {
        return put_section_value_admin(instance, section, incoming);
    }
    let Some(object) = incoming.as_object() else {
        return Err(RemoteSettingsError::BadRequest(
            "settings section payload must be a JSON object".into(),
        ));
    };
    let current = get_section_value(instance, section)
        .map_err(RemoteSettingsError::Internal)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut shared = Map::new();
    for (key, value) in object {
        if !is_personal_key(key) || HOUSE_DEFAULTS.contains(&key.as_str()) {
            shared.insert(key.clone(), value.clone());
        } else if let Some(parts) = admin_parts_into(key, value, current.get(key)) {
            shared.insert(key.clone(), parts);
        }
    }
    put_section_value_admin(instance, section, &Value::Object(shared))?;
    put_personal_keys(instance, user, section, incoming)
}

/// Forget `user`'s own personal settings, so they read the instance's
/// again. Only for a user with a file of their own.
pub fn reset_personal(user: &UserDb) -> Result<(), String> {
    let names: Vec<&str> = SettingsSection::FRONTEND_SECTIONS
        .iter()
        .map(|s| s.as_str())
        .collect();
    user.settings_file().settings_delete_sections(&names)
}

/// The instance's `key` with `value`'s [`ADMIN_PARTS`] put in it; `None`
/// when `key` has none.
fn admin_parts_into(key: &str, value: &Value, current: Option<&Value>) -> Option<Value> {
    if !ADMIN_PARTS.iter().any(|(part_of, _)| *part_of == key) {
        return None;
    }
    let mut instance = current
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let object = instance.as_object_mut()?;
    for (part_of, part) in ADMIN_PARTS {
        if *part_of != key {
            continue;
        }
        match value.get(*part) {
            Some(given) => {
                object.insert((*part).to_string(), given.clone());
            }
            None => {
                object.remove(*part);
            }
        }
    }
    Some(instance)
}

/// Put `seen`'s [`ADMIN_PARTS`] of `key` in `value`, or take them out when
/// `seen` has none.
fn keep_admin_parts(key: &str, value: &mut Value, seen: Option<&Value>) {
    for (part_of, part) in ADMIN_PARTS {
        if *part_of != key {
            continue;
        }
        let Some(object) = value.as_object_mut() else {
            continue;
        };
        match seen.and_then(|v| v.get(*part)) {
            Some(kept) => {
                object.insert((*part).to_string(), kept.clone());
            }
            None => {
                object.remove(*part);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An instance and one user with a file of their own.
    fn server() -> (InstanceDb, UserDb) {
        (InstanceDb::open_in_memory(), UserDb::open_in_memory())
    }

    #[test]
    fn every_personal_key_is_a_frontend_setting() {
        for key in PERSONAL_KEYS {
            assert!(section_for_app_key(key).is_frontend(), "{key}");
        }
    }

    #[test]
    fn a_user_sees_the_instances_value_until_they_set_their_own() {
        let (instance, ann) = server();
        let bob = UserDb::open_in_memory();
        put_section_value(
            &instance,
            SettingsSection::Ui,
            &json!({ "theme": "dark", "leanMode": true }),
        )
        .unwrap();
        assert_eq!(value_for(&instance, &ann, "theme"), Some(json!("dark")));

        put_personal_keys(
            &instance,
            &ann,
            SettingsSection::Ui,
            &json!({ "theme": "warm", "leanMode": false }),
        )
        .unwrap();
        assert_eq!(value_for(&instance, &ann, "theme"), Some(json!("warm")));
        // An instance key is left as it was, and Bob still has the default.
        assert_eq!(value_for(&instance, &ann, "leanMode"), Some(json!(true)));
        assert_eq!(value_for(&instance, &bob, "theme"), Some(json!("dark")));
        let all = load_all_frontend_for(&instance, &ann).unwrap();
        assert_eq!(all.sections["ui"]["theme"], json!("warm"));
        assert_eq!(all.sections["ui"]["leanMode"], json!(true));
    }

    #[test]
    fn an_admins_change_splits_between_the_instance_and_their_own() {
        let (instance, ann) = server();
        let bob = UserDb::open_in_memory();
        put_section_value_split(
            &instance,
            &ann,
            SettingsSection::Ui,
            &json!({ "theme": "calm", "leanMode": true }),
        )
        .unwrap();
        assert_eq!(value_for(&instance, &bob, "leanMode"), Some(json!(true)));
        assert_eq!(value_for(&instance, &ann, "theme"), Some(json!("calm")));
        // The theme is a house default: Bob, who never chose one, has it.
        assert_eq!(value_for(&instance, &bob, "theme"), Some(json!("calm")));
    }

    #[test]
    fn a_key_left_at_the_house_default_keeps_following_it() {
        let (instance, bob) = server();
        put_section_value(&instance, SettingsSection::Ui, &json!({ "theme": "dark" })).unwrap();
        // The window sends the whole section when one key changes.
        put_personal_keys(
            &instance,
            &bob,
            SettingsSection::Ui,
            &json!({ "theme": "dark", "accentColor": "teal" }),
        )
        .unwrap();
        put_section_value(&instance, SettingsSection::Ui, &json!({ "theme": "light" })).unwrap();
        assert_eq!(value_for(&instance, &bob, "theme"), Some(json!("light")));
        assert_eq!(
            value_for(&instance, &bob, "accentColor"),
            Some(json!("teal"))
        );
    }

    #[test]
    fn an_admins_own_prompt_and_folders_stay_theirs() {
        let (instance, ann) = server();
        let bob = UserDb::open_in_memory();
        put_section_value_split(
            &instance,
            &ann,
            SettingsSection::Inference,
            &json!({ "customSystemPrompt": "Call me Ann.", "thinkingEnabled": false }),
        )
        .unwrap();
        assert_eq!(value_for(&instance, &bob, "customSystemPrompt"), None);
        assert_eq!(
            value_for(&instance, &bob, "thinkingEnabled"),
            Some(json!(false))
        );
        assert_eq!(
            value_for(&instance, &ann, "customSystemPrompt"),
            Some(json!("Call me Ann."))
        );
    }

    #[test]
    fn a_users_skills_follow_the_folders_an_admin_names_later() {
        let (instance, ann) = server();
        let bob = UserDb::open_in_memory();
        put_personal_keys(
            &instance,
            &bob,
            SettingsSection::Code,
            &json!({ "skills": { "disabled": ["x"] } }),
        )
        .unwrap();
        put_section_value_split(
            &instance,
            &ann,
            SettingsSection::Code,
            &json!({ "skills": { "extraDirs": ["/srv/skills"], "disabled": ["y"] } }),
        )
        .unwrap();
        let skills = value_for(&instance, &bob, "skills").unwrap();
        assert_eq!(skills["extraDirs"], json!(["/srv/skills"]));
        assert_eq!(skills["disabled"], json!(["x"]));
        // Ann's own choice of skills is not the instance's.
        let shared = get_section_value(&instance, SettingsSection::Code)
            .unwrap()
            .unwrap();
        assert_eq!(shared["skills"], json!({ "extraDirs": ["/srv/skills"] }));
    }

    #[test]
    fn only_an_admin_changes_the_folders_skills_are_read_from() {
        let (instance, bob) = server();
        put_section_value(
            &instance,
            SettingsSection::Code,
            &json!({ "skills": { "extraDirs": ["/srv/skills"], "disabled": [] } }),
        )
        .unwrap();
        put_personal_keys(
            &instance,
            &bob,
            SettingsSection::Code,
            &json!({ "skills": { "extraDirs": ["/srv/users"], "disabled": ["x"] } }),
        )
        .unwrap();
        let skills = value_for(&instance, &bob, "skills").unwrap();
        assert_eq!(skills["extraDirs"], json!(["/srv/skills"]));
        assert_eq!(skills["disabled"], json!(["x"]));
    }

    #[test]
    fn on_the_desktop_a_users_settings_are_the_instances() {
        let instance = InstanceDb::open_in_memory();
        let user = instance.user();
        put_personal_keys(
            &instance,
            &user,
            SettingsSection::Ui,
            &json!({ "theme": "bold" }),
        )
        .unwrap();
        assert_eq!(
            get_section_value(&instance, SettingsSection::Ui).unwrap(),
            Some(json!({ "theme": "bold" }))
        );
    }
}
