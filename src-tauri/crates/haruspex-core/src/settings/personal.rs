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
//! Their email and calendar accounts are theirs alone (`integrations`,
//! [`OWN_ONLY`]): a user who has none reads none, not the instance's, and the
//! passwords are kept under their own prefix (`secrets::owned_key` in the
//! services). [`take_accounts`] moves the accounts saved before there were
//! users to the first admin.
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
    "integrations",
    "memoryEnabled",
    "memoryConfirmWrites",
    // media
    "ttsVoice",
    "audioOutputDevice",
    "audioInputDevice",
    "speechLanguage",
    "conversationVoice",
    "conversationReadAll",
    // code
    "codeCustomSystemPrompt",
    "skills",
    "codeHelpers",
    "codeMaxIterations",
    "codeMaxIterationsEnabled",
    "codeLastRoot",
    "codeLastWslDistro",
    "codeNewWorktree",
    "codeProjectsFolder",
    "codeProjectsWslDistro",
    "codeNewSessionMode",
    "codeLastDeploy",
    "codeLastTemplate",
    "codeSidebarWidth",
    "codeSidebarOpen",
];

/// Parts of a personal key that belong to the instance: `skills.extraDirs`
/// names folders on the server to read skills from, and `integrations.mcp`
/// the MCP servers it runs. Every user reads the instance's, and only an
/// admin changes them.
const ADMIN_PARTS: &[(&str, &str)] = &[("skills", "extraDirs"), ("integrations", "mcp")];

/// Personal keys that never fall back to the instance's value: a user who
/// never set one has only its [`ADMIN_PARTS`]. Email and calendar accounts
/// are one person's, and the instance's are an admin's from before there
/// were users.
const OWN_ONLY: &[&str] = &["integrations"];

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
    "speechLanguage",
    "conversationVoice",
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
/// [`ADMIN_PARTS`] put back in them. An [`OWN_ONLY`] key `own` lacks keeps
/// only the instance's admin parts.
fn overlay(base: Option<Value>, own: Option<Value>) -> Option<Value> {
    let own = match own {
        Some(Value::Object(own)) => own,
        _ => Map::new(),
    };
    let mut merged = match base {
        Some(Value::Object(map)) => map,
        other => {
            if own.is_empty() {
                return other;
            }
            Map::new()
        }
    };
    for key in OWN_ONLY {
        if own.contains_key(*key) {
            continue;
        }
        if let Some(shared) = merged.get(*key).cloned() {
            let mut kept = Value::Object(Map::new());
            keep_admin_parts(key, &mut kept, Some(&shared));
            merged.insert((*key).to_string(), kept);
        }
    }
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
    let base = if user.same_file_as(instance) {
        Map::new()
    } else {
        section_map(instance, section)?
    };
    put_personal_keys_over(&base, user, section, incoming)
}

/// The instance's `section`, empty when nothing is saved there.
fn section_map(
    instance: &InstanceDb,
    section: SettingsSection,
) -> Result<Map<String, Value>, RemoteSettingsError> {
    Ok(get_section_value(instance, section)
        .map_err(RemoteSettingsError::Internal)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default())
}

/// [`put_personal_keys`], where the user was shown the instance's `base`.
fn put_personal_keys_over(
    base: &Map<String, Value>,
    user: &UserDb,
    section: SettingsSection,
    incoming: &Map<String, Value>,
) -> Result<(), RemoteSettingsError> {
    let internal = RemoteSettingsError::Internal;
    let file = user.settings_file();
    let mut own = get_section_value(&file, section)
        .map_err(internal)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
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
        let follows = !OWN_ONLY.contains(&key.as_str());
        // A `[REDACTED]` the window read and sent back keeps what it stood
        // for: theirs, or the instance's value they were shown.
        let shown = own.get(key).or(shared.as_ref().filter(|_| follows));
        if !super::preserve_redacted_values(shown, &mut value) {
            return Err(RemoteSettingsError::BadRequest(format!(
                "Setting '{key}' contains a [REDACTED] placeholder with no existing value"
            )));
        }
        if follows && !own.contains_key(key) && shared.as_ref() == Some(&value) {
            continue;
        }
        own.insert(key.clone(), value);
    }
    put_section_value(&file, section, &Value::Object(own)).map_err(internal)
}

/// An admin's change on a server where each user has their own file: the
/// instance's keys go to the instance, their personal keys to their own,
/// and the [`HOUSE_DEFAULTS`] and [`ADMIN_PARTS`] to both. The window sends a
/// section whole, so a house default moves only when the admin changed it,
/// not when theirs already differed. What they chose is kept as their own,
/// so another admin's choice doesn't replace it.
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
    let current = section_map(instance, section)?;
    let shown = get_section_value_for(instance, user, section)
        .map_err(RemoteSettingsError::Internal)?
        .unwrap_or_default();
    let mut shared = Map::new();
    for (key, value) in object {
        if !is_personal_key(key) {
            shared.insert(key.clone(), value.clone());
        } else if HOUSE_DEFAULTS.contains(&key.as_str()) {
            if shown.get(key) != Some(value) {
                shared.insert(key.clone(), value.clone());
            }
        } else if let Some(parts) = admin_parts_into(key, value, current.get(key)) {
            shared.insert(key.clone(), parts);
        }
    }
    put_section_value_admin(instance, section, &Value::Object(shared))?;
    put_personal_keys_over(&current, user, section, object)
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

/// The instance's [`OWN_ONLY`] settings less their [`ADMIN_PARTS`]: the
/// accounts saved before there were users, which [`take_accounts`] moves.
/// `None` when there are none.
pub fn accounts_to_take(instance: &InstanceDb) -> Result<Option<Value>, String> {
    let Some(Value::Object(shared)) = get_section_value(instance, SettingsSection::Integrations)?
    else {
        return Ok(None);
    };
    let mut moving = Map::new();
    for key in OWN_ONLY {
        let Some(value) = shared.get(*key) else {
            continue;
        };
        let mut personal = value.clone();
        keep_admin_parts(key, &mut personal, None);
        if !personal.as_object().is_some_and(Map::is_empty) {
            moving.insert((*key).to_string(), personal);
        }
    }
    Ok((!moving.is_empty()).then_some(Value::Object(moving)))
}

/// Move [`accounts_to_take`] to `user`, the first admin, leaving the
/// instance only their [`ADMIN_PARTS`]. Returns what moved; `None` when there
/// was nothing to. Safe to call at every start: a user who already has their
/// own keeps them, and the instance's are cleared all the same.
pub fn take_accounts(instance: &InstanceDb, user: &UserDb) -> Result<Option<Value>, String> {
    if user.same_file_as(instance) {
        return Ok(None);
    }
    let Some(Value::Object(moving)) = accounts_to_take(instance)? else {
        return Ok(None);
    };
    let section = SettingsSection::Integrations;
    let mut shared = get_section_value(instance, section)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let file = user.settings_file();
    let mut own = get_section_value(&file, section)?
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    for (key, personal) in &moving {
        if !own.contains_key(key) {
            own.insert(key.clone(), personal.clone());
        }
        let mut kept = Value::Object(Map::new());
        keep_admin_parts(key, &mut kept, shared.get(key));
        shared.insert(key.clone(), kept);
    }
    put_section_value(&file, section, &Value::Object(own))?;
    put_section_value(instance, section, &Value::Object(shared))?;
    Ok(Some(Value::Object(moving)))
}

/// The secret-store keys `accounts` (what [`accounts_to_take`] returns) keep
/// their passwords under: each email and calendar account's `passwordRef`.
pub fn password_refs(accounts: &Value) -> Vec<String> {
    let mut refs = Vec::new();
    for kind in ["email", "dav"] {
        let list = accounts
            .get("integrations")
            .and_then(|i| i.get(kind))
            .and_then(|k| k.get("accounts"))
            .and_then(Value::as_array);
        for account in list.into_iter().flatten() {
            if let Some(key) = account.get("passwordRef").and_then(Value::as_str) {
                if crate::secrets::is_personal(key) {
                    refs.push(key.to_string());
                }
            }
        }
    }
    refs
}

/// Give the email and calendar accounts saved before there were users to
/// `admin`, the first admin (`user_files::first_admin`), whose file is
/// `admin_db`: their passwords move under the admin's prefix
/// (`secrets::owned_key`) first, then the accounts into the admin's own
/// settings ([`take_accounts`]). Every start calls it; once done it finds
/// nothing to move. A stop between the two leaves the passwords moved and the
/// accounts still to move, which the next start finishes.
pub fn give_accounts(
    instance: &InstanceDb,
    admin: &str,
    admin_db: &UserDb,
    secrets: &dyn crate::secrets::SecretStore,
) -> Result<(), String> {
    if admin_db.same_file_as(instance) {
        return Ok(());
    }
    let Some(accounts) = accounts_to_take(instance)? else {
        return Ok(());
    };
    for key in password_refs(&accounts) {
        let Some(value) = secrets.get_secret(&key)? else {
            continue;
        };
        secrets.set_secret(&crate::secrets::owned_key(Some(admin), &key)?, &value)?;
        secrets.delete_secret(&key)?;
    }
    take_accounts(instance, admin_db)?;
    log::info!(
        "[users] the email and calendar accounts saved before there were users are now the first admin's"
    );
    Ok(())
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
    fn an_admins_own_choice_survives_another_admins() {
        let (instance, ann) = server();
        let cat = UserDb::open_in_memory();
        let ui = SettingsSection::Ui;
        put_section_value(&instance, ui, &json!({ "theme": "dark", "uiScale": 1 })).unwrap();
        let pick = |who: &UserDb, theme: &str| {
            let whole = json!({ "theme": theme, "uiScale": 1 });
            put_section_value_split(&instance, who, ui, &whole).unwrap();
        };
        pick(&ann, "calm");
        pick(&cat, "warm");
        assert_eq!(value_for(&instance, &ann, "theme"), Some(json!("calm")));
        assert_eq!(value_for(&instance, &cat, "theme"), Some(json!("warm")));
        let bob = UserDb::open_in_memory();
        assert_eq!(value_for(&instance, &bob, "theme"), Some(json!("warm")));
        // What Ann left alone she still follows.
        put_section_value_split(&instance, &cat, ui, &json!({ "uiScale": 2 })).unwrap();
        assert_eq!(value_for(&instance, &ann, "uiScale"), Some(json!(2)));
    }

    #[test]
    fn an_admins_unrelated_change_leaves_the_house_defaults() {
        let (instance, ann) = server();
        let cat = UserDb::open_in_memory();
        let ui = SettingsSection::Ui;
        // Cat chose hers before she was an admin.
        put_personal_keys(&instance, &cat, ui, &json!({ "theme": "warm" })).unwrap();
        put_section_value_split(&instance, &ann, ui, &json!({ "theme": "dark" })).unwrap();
        let whole = json!({ "theme": "warm", "leanMode": true });
        put_section_value_split(&instance, &cat, ui, &whole).unwrap();
        let bob = UserDb::open_in_memory();
        assert_eq!(value_for(&instance, &bob, "leanMode"), Some(json!(true)));
        assert_eq!(value_for(&instance, &bob, "theme"), Some(json!("dark")));
        assert_eq!(value_for(&instance, &cat, "theme"), Some(json!("warm")));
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
    fn each_user_speaks_their_own_language_to_the_servers_speech_model() {
        let (instance, bob) = server();
        let ann = UserDb::open_in_memory();
        let media = SettingsSection::Media;
        put_section_value(&instance, media, &json!({ "speechModel": "nano" })).unwrap();
        for (user, language) in [(&ann, "fr"), (&bob, "de")] {
            put_personal_keys(
                &instance,
                user,
                media,
                &json!({ "speechLanguage": language }),
            )
            .unwrap();
        }
        assert_eq!(
            value_for(&instance, &ann, "speechLanguage"),
            Some(json!("fr"))
        );
        assert_eq!(
            value_for(&instance, &bob, "speechLanguage"),
            Some(json!("de"))
        );
        assert_eq!(
            value_for(&instance, &bob, "speechModel"),
            Some(json!("nano"))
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
    fn a_user_never_reads_the_instances_accounts() {
        let (instance, bob) = server();
        put_section_value(
            &instance,
            SettingsSection::Integrations,
            &json!({ "integrations": {
                "email": { "accounts": [{ "id": "ann-mail" }] },
                "mcp": { "servers": [{ "id": "files" }] }
            } }),
        )
        .unwrap();
        assert_eq!(
            value_for(&instance, &bob, "integrations"),
            Some(json!({ "mcp": { "servers": [{ "id": "files" }] } }))
        );
        // Their own accounts, sent with the instance's MCP servers changed.
        put_personal_keys(
            &instance,
            &bob,
            SettingsSection::Integrations,
            &json!({ "integrations": {
                "email": { "accounts": [{ "id": "bob-mail" }] },
                "mcp": { "servers": [] }
            } }),
        )
        .unwrap();
        let seen = value_for(&instance, &bob, "integrations").unwrap();
        assert_eq!(seen["email"]["accounts"][0]["id"], json!("bob-mail"));
        assert_eq!(seen["mcp"]["servers"][0]["id"], json!("files"));
        let all = load_all_frontend_for(&instance, &UserDb::open_in_memory()).unwrap();
        assert_eq!(
            all.sections["integrations"]["integrations"],
            json!({ "mcp": { "servers": [{ "id": "files" }] } })
        );
    }

    #[test]
    fn a_secret_read_back_redacted_keeps_its_value() {
        let (instance, bob) = server();
        let mine = json!({ "integrations": {
            "email": { "accounts": [{ "id": "e1", "passwordRef": "email:e1" }] }
        } });
        put_personal_keys(&instance, &bob, SettingsSection::Integrations, &mine).unwrap();
        let echoed = json!({ "integrations": {
            "email": { "accounts": [{ "id": "e1", "passwordRef": "[REDACTED]" }] }
        } });
        put_personal_keys(&instance, &bob, SettingsSection::Integrations, &echoed).unwrap();
        let seen = value_for(&instance, &bob, "integrations").unwrap();
        assert_eq!(
            seen["email"]["accounts"][0]["passwordRef"],
            json!("email:e1")
        );
        // A placeholder with nothing behind it is refused, not saved.
        let other = UserDb::open_in_memory();
        assert!(
            put_personal_keys(&instance, &other, SettingsSection::Integrations, &echoed).is_err()
        );
    }

    #[test]
    fn the_accounts_from_before_users_go_to_the_first_admin() {
        let (instance, ann) = server();
        let bob = UserDb::open_in_memory();
        let saved = json!({ "integrations": {
            "email": { "accounts": [{ "id": "e1", "passwordRef": "email:e1" }] },
            "dav": { "accounts": [] },
            "mcp": { "servers": [{ "id": "files" }] }
        }, "browserPath": "/usr/bin/chromium" });
        put_section_value(&instance, SettingsSection::Integrations, &saved).unwrap();

        let moved = take_accounts(&instance, &ann).unwrap().unwrap();
        assert_eq!(
            moved["integrations"]["email"]["accounts"][0]["passwordRef"],
            json!("email:e1")
        );
        let seen = value_for(&instance, &ann, "integrations").unwrap();
        assert_eq!(seen["email"]["accounts"][0]["id"], json!("e1"));
        assert_eq!(seen["mcp"]["servers"][0]["id"], json!("files"));
        let shared = get_section_value(&instance, SettingsSection::Integrations)
            .unwrap()
            .unwrap();
        assert_eq!(
            shared["integrations"],
            json!({ "mcp": { "servers": [{ "id": "files" }] } })
        );
        assert_eq!(shared["browserPath"], json!("/usr/bin/chromium"));
        assert_eq!(
            value_for(&instance, &bob, "integrations"),
            Some(json!({ "mcp": { "servers": [{ "id": "files" }] } }))
        );
        // A second start finds nothing left to move.
        assert_eq!(take_accounts(&instance, &ann).unwrap(), None);
    }

    #[test]
    fn the_accounts_passwords_go_to_the_first_admin_with_them() {
        use crate::secrets::{MemorySecretStore, SecretStore};
        let (instance, anns) = server();
        let ann = "0b9e1c1e-3a52-4f43-9d4c-6a1f2c5d7e80";
        put_section_value(
            &instance,
            SettingsSection::Integrations,
            &json!({ "integrations": {
                "email": { "accounts": [{ "id": "e1", "passwordRef": "email:e1" }] },
                "dav": { "accounts": [{ "id": "d1", "passwordRef": "dav:d1" }] },
                "mcp": { "servers": [] }
            } }),
        )
        .unwrap();
        let secrets = MemorySecretStore::new()
            .with_secret("email:e1", "mail-password")
            .with_secret("dav:d1", "calendar-password")
            .with_secret("apikey:k1", "the-instances-key");

        give_accounts(&instance, ann, &anns, &secrets).unwrap();
        let get = |key: &str| secrets.get_secret(key).unwrap();
        assert_eq!(
            get(&format!("u:{ann}:email:e1")).as_deref(),
            Some("mail-password")
        );
        assert_eq!(
            get(&format!("u:{ann}:dav:d1")).as_deref(),
            Some("calendar-password")
        );
        assert_eq!(get("email:e1"), None);
        assert_eq!(get("apikey:k1").as_deref(), Some("the-instances-key"));
        let seen = value_for(&instance, &anns, "integrations").unwrap();
        assert_eq!(seen["email"]["accounts"][0]["id"], json!("e1"));

        // The next start has nothing left to move.
        give_accounts(&instance, ann, &anns, &secrets).unwrap();
        assert_eq!(
            get(&format!("u:{ann}:email:e1")).as_deref(),
            Some("mail-password")
        );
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
