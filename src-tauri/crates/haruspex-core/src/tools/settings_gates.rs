//! The settings that turn tools off: a switch for a whole family, or a
//! backend that is not set up.
//!
//! A Code helper's tool (`check_3d`) has its own switch in Settings → Code →
//! Helpers, which a job's turn is not held to: a job gets the helpers its
//! tool list names, as in the window (`helperToolOffered`).
//!
//! Such a tool is neither offered nor run: the turn gets its name in
//! `AgentTurnConfig::switched_off_tools`, which the loop applies to the
//! registry's offer and again to each call.

use serde_json::Value;

use crate::db::{InstanceDb, UserDb};
use crate::settings::{get_section_value, section_for_app_key};
use crate::tools::native::model_3d_gen::{GENERATE_3D_MODEL, RIG_3D_MODEL};

/// One switch: the setting, what it is when never saved, and the tool
/// families it turns off when false.
struct Switch {
    setting: &'static str,
    default_on: bool,
    families: &'static [&'static str],
}

/// The defaults are the ones in `src/lib/stores/settings/defaults.ts`.
const SWITCHES: &[Switch] = &[
    Switch {
        setting: "sandboxEnabled",
        default_on: true,
        families: &["python"],
    },
    Switch {
        setting: "screenCaptureEnabled",
        default_on: false,
        families: &["screen"],
    },
    Switch {
        setting: "notebooksTab",
        default_on: true,
        families: &["notebooks"],
    },
    Switch {
        setting: "videoEditingEnabled",
        default_on: false,
        families: &["video"],
    },
];

/// `key` as `user` sees it (`settings::personal`), or the instance's.
fn setting_for(db: &InstanceDb, user: Option<&UserDb>, key: &str) -> Option<Value> {
    match user {
        Some(user) => crate::settings::personal::value_for(db, user, key),
        None => setting(db, key),
    }
}

fn setting(db: &InstanceDb, key: &str) -> Option<Value> {
    get_section_value(db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// The entries of a list of models that are on: an entry is turned off with
/// `disabled: true` (`src/lib/generation/entry.ts`).
pub fn enabled_entries(db: &InstanceDb, key: &str) -> Vec<Value> {
    let mut entries = match setting(db, key) {
        Some(Value::Array(entries)) => entries,
        _ => Vec::new(),
    };
    entries.retain(|entry| entry.get("disabled").and_then(Value::as_bool) != Some(true));
    entries
}

/// The generation tools whose backend is not set up in Settings: pictures
/// need an image model, songs a music server, sound effects a sound model,
/// 3D models and rigging a model of each kind, video a video model. The same
/// rules as `imageGeneration`, `musicGeneration` and `videoGeneration` in
/// `src/lib/agent/tools/registry/schema.ts`.
pub fn tools_without_a_backend(db: &InstanceDb) -> Vec<&'static str> {
    let mut off = Vec::new();
    if enabled_entries(db, "imageModels").is_empty() {
        off.extend([
            "generate_image",
            "edit_image",
            "upscale_image",
            "make_asset",
        ]);
    }
    if enabled_entries(db, "musicModels").is_empty() {
        off.extend(["generate_music", "edit_music"]);
    }
    if enabled_entries(db, "soundModels").is_empty() {
        off.push("generate_sound");
    }
    if enabled_entries(db, "model3dModels").is_empty() {
        off.push(GENERATE_3D_MODEL);
    }
    if enabled_entries(db, "rigModels").is_empty() {
        off.push(RIG_3D_MODEL);
    }
    if enabled_entries(db, "videoModels").is_empty() {
        off.extend(["generate_video", "upscale_video"]);
    }
    off
}

/// The Code helpers the host runs, by tool: the id Settings → Code → Helpers
/// switches each with (`src/lib/helpers/*/helper.ts`).
pub const CODE_HELPER_TOOLS: &[(&str, &str)] = &[
    ("check_3d", "3d"),
    ("delegate_3d", "3d"),
    ("show_preview", "preview"),
    ("preview_screenshot", "preview"),
    ("preview_console", "preview"),
    ("preview_read", "preview"),
    ("preview_act", "preview"),
    ("draw_texture", "textures"),
    ("make_asset", "assets"),
    ("todo_write", "todos"),
];

/// The helpers that are on until switched off (`defaultOn` in their
/// `helper.ts`); every other is off until switched on.
const CODE_HELPERS_ON_BY_DEFAULT: &[&str] = &["preview", "textures", "assets", "todos"];

/// The helpers a session's own list may leave unsaid (`followsSettings` in
/// their `helper.ts`): they came after sessions had lists of their own, so a
/// list that names neither the id nor `-id` leaves them to Settings.
const FOLLOWS_SETTINGS: &[&str] = &["textures", "assets", "todos"];

/// What a session's own list says of `helper`: on, off, or None to follow
/// Settings.
fn session_choice(chosen: &[String], helper: &str) -> Option<bool> {
    if chosen.iter().any(|id| id == helper) {
        return Some(true);
    }
    let unsaid = FOLLOWS_SETTINGS.contains(&helper)
        && !chosen.iter().any(|id| id.strip_prefix('-') == Some(helper));
    (!unsaid).then_some(false)
}

/// The Code helpers' tools whose helper is off, bar those the turn names itself (`named`): a job's. A Code session that
/// chose its own helpers (`session`, the ids it stored) has those, whatever
/// Settings says (`sessionHelpers`).
pub fn code_helpers_switched_off(
    db: &InstanceDb,
    user: Option<&UserDb>,
    session: Option<&[String]>,
    named: impl Fn(&str) -> bool,
) -> Vec<&'static str> {
    let helpers = setting_for(db, user, "codeHelpers");
    CODE_HELPER_TOOLS
        .iter()
        .filter(|(tool, helper)| {
            let on = session
                .and_then(|chosen| session_choice(chosen, helper))
                .unwrap_or_else(|| {
                    helpers
                        .as_ref()
                        .and_then(|h| h.get(*helper))
                        .and_then(Value::as_bool)
                        .unwrap_or(CODE_HELPERS_ON_BY_DEFAULT.contains(helper))
                });
            !on && !named(tool)
        })
        .map(|(tool, _)| *tool)
        .collect()
}

/// What separates a Code subtask's session id from its parent's
/// (`code::subtasks::subtask_session_id`).
pub const SUBTASK_SESSION_MARK: &str = "#subtask-";

/// The parent session of a subtask's session id, or None for any other.
pub fn subtask_parent(session_id: &str) -> Option<&str> {
    session_id
        .split_once(SUBTASK_SESSION_MARK)
        .map(|(parent, _)| parent)
}

/// The helpers a Code session chose for itself (its `helpers` column, a JSON
/// list of ids); `None` when it chose none and follows Settings.
pub fn session_helpers(user: &crate::db::UserDb, session_id: &str) -> Option<Vec<String>> {
    // A subtask has its parent session's helpers.
    let session_id = subtask_parent(session_id).unwrap_or(session_id);
    let stored = user.load_code_session(session_id).ok()?.helpers?;
    serde_json::from_str(&stored).ok()
}

/// The tool families switched off in Settings right now.
pub fn families_switched_off(db: &InstanceDb, user: Option<&UserDb>) -> Vec<&'static str> {
    let mut off: Vec<&'static str> = SWITCHES
        .iter()
        .filter(|switch| {
            !setting_for(db, user, switch.setting)
                .and_then(|v| v.as_bool())
                .unwrap_or(switch.default_on)
        })
        .flat_map(|switch| switch.families.iter().copied())
        .collect();
    // Camera tools need a camera.
    let has_camera = setting(db, "cameras")
        .and_then(|v| v.as_array().map(|cameras| !cameras.is_empty()))
        .unwrap_or(false);
    if !has_camera {
        off.push("camera");
    }
    off
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::put_section_value;
    use serde_json::json;

    fn db() -> (tempfile::TempDir, InstanceDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("gates.db")).unwrap();
        (dir, db)
    }

    fn save(db: &InstanceDb, key: &str, value: Value) {
        let section = section_for_app_key(key);
        let mut stored = get_section_value(db, section)
            .unwrap()
            .unwrap_or_else(|| json!({}));
        stored[key] = value;
        put_section_value(db, section, &stored).unwrap();
    }

    #[test]
    fn a_code_turn_gets_a_helper_only_while_it_is_on_and_a_job_whenever_it_names_it() {
        let (_dir, db) = db();
        let code_turn = |_: &str| false;
        let job_naming_it = |name: &str| name == "check_3d";
        // Off until switched on.
        assert_eq!(
            code_helpers_switched_off(&db, None, None, code_turn),
            ["check_3d", "delegate_3d"]
        );
        assert_eq!(
            code_helpers_switched_off(&db, None, None, job_naming_it),
            ["delegate_3d"]
        );
        save(&db, "codeHelpers", json!({ "3d": false }));
        assert_eq!(
            code_helpers_switched_off(&db, None, None, code_turn),
            ["check_3d", "delegate_3d"]
        );
        assert_eq!(
            code_helpers_switched_off(&db, None, None, job_naming_it),
            ["delegate_3d"]
        );
        save(&db, "codeHelpers", json!({ "3d": true }));
        assert!(code_helpers_switched_off(&db, None, None, code_turn).is_empty());
    }

    #[test]
    fn web_preview_is_on_until_switched_off() {
        let (_dir, db) = db();
        let code_turn = |_: &str| false;
        let off = || code_helpers_switched_off(&db, None, None, code_turn);
        assert!(!off().contains(&"show_preview"));
        save(&db, "codeHelpers", json!({ "preview": false }));
        assert!(off().contains(&"show_preview"));
        save(&db, "codeHelpers", json!({ "preview": true }));
        assert!(!off().contains(&"show_preview"));
    }

    #[test]
    fn a_code_session_that_chose_its_helpers_has_those_whatever_settings_says() {
        let (_dir, db) = db();
        let code_turn = |_: &str| false;
        let chose = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Off in Settings, on in the session.
        assert!(
            code_helpers_switched_off(&db, None, Some(&chose(&["3d", "preview"])), code_turn)
                .is_empty()
        );
        // On in Settings, left out by the session.
        save(&db, "codeHelpers", json!({ "3d": true }));
        assert_eq!(
            code_helpers_switched_off(&db, None, Some(&chose(&[])), code_turn),
            [
                "check_3d",
                "delegate_3d",
                "show_preview",
                "preview_screenshot",
                "preview_console",
                "preview_read",
                "preview_act"
            ]
        );
    }

    /// The window's `sessionHelpers` is held to the same table
    /// (`src/lib/helpers/registry.test.ts`).
    #[test]
    fn a_list_that_leaves_a_later_helper_unsaid_follows_settings_for_it() {
        let (_dir, db) = db();
        let on = |list: Option<&[&str]>| {
            let list: Option<Vec<String>> = list.map(|l| l.iter().map(|s| s.to_string()).collect());
            !code_helpers_switched_off(&db, None, list.as_deref(), |_| false)
                .contains(&"draw_texture")
        };
        // (the session's list, on while Settings is on, on while it is off)
        let table: [(Option<&[&str]>, bool, bool); 5] = [
            (None, true, false),
            (Some(&["3d"]), true, false),
            (Some(&["textures"]), true, true),
            (Some(&["-textures"]), false, false),
            (Some(&[]), true, false),
        ];
        // Never saved is on.
        for (list, want, _) in table {
            assert_eq!(on(list), want, "{list:?}");
        }
        for switch in [true, false] {
            save(&db, "codeHelpers", json!({ "textures": switch }));
            for (list, when_on, when_off) in table {
                let want = if switch { when_on } else { when_off };
                assert_eq!(on(list), want, "{list:?}, Settings {switch}");
            }
        }
    }

    #[test]
    fn a_sessions_own_helpers_are_read_from_its_row() {
        let (_dir, db) = db();
        let root = tempfile::tempdir().unwrap();
        let id = db
            .user()
            .create_code_session(&root.path().to_string_lossy(), None, None)
            .unwrap()
            .id;
        assert_eq!(session_helpers(&db.user(), &id), None);
        assert_eq!(session_helpers(&db.user(), "nope"), None);
        db.user()
            .update_code_session_meta(
                &id,
                &crate::db::CodeSessionMetaPatch {
                    helpers: Some(Some(r#"["3d"]"#.to_string())),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            session_helpers(&db.user(), &id),
            Some(vec!["3d".to_string()])
        );
        // Its subtasks have the same.
        let sub = format!("{id}{SUBTASK_SESSION_MARK}abc123");
        assert_eq!(subtask_parent(&sub), Some(id.as_str()));
        assert_eq!(
            session_helpers(&db.user(), &sub),
            Some(vec!["3d".to_string()])
        );
    }

    #[test]
    fn nothing_saved_means_the_defaults() {
        let (_dir, db) = db();
        let mut off = families_switched_off(&db, None);
        off.sort_unstable();
        // Python and notebooks are on until switched off; the rest are off
        // until switched on, and there is no camera.
        assert_eq!(off, ["camera", "screen", "video"]);
    }

    #[test]
    fn a_generation_tool_needs_its_backend() {
        let (_dir, db) = db();
        // Nothing is set up on a new install.
        assert_eq!(
            tools_without_a_backend(&db),
            [
                "generate_image",
                "edit_image",
                "upscale_image",
                "make_asset",
                "generate_music",
                "edit_music",
                "generate_sound",
                "generate_3d_model",
                "rig_3d_model",
                "generate_video",
                "upscale_video"
            ]
        );
        save(
            &db,
            "imageModels",
            json!([{ "name": "Ming", "disabled": false }]),
        );
        save(&db, "musicModels", json!([{ "name": "acestep" }]));
        save(&db, "soundModels", json!([{ "name": "moss" }]));
        save(&db, "model3dModels", json!([{ "name": "trellis" }]));
        // A model that is listed and switched off is no backend.
        save(
            &db,
            "videoModels",
            json!([{ "name": "wan", "disabled": true }]),
        );
        assert_eq!(
            tools_without_a_backend(&db),
            ["rig_3d_model", "generate_video", "upscale_video"]
        );
    }

    #[test]
    fn music_is_on_while_a_music_model_is() {
        let (_dir, db) = db();
        assert!(tools_without_a_backend(&db).contains(&"generate_music"));
        save(&db, "musicModels", json!([{ "name": "x" }]));
        assert!(!tools_without_a_backend(&db).contains(&"generate_music"));
        save(
            &db,
            "musicModels",
            json!([{ "name": "x", "disabled": true }]),
        );
        assert!(tools_without_a_backend(&db).contains(&"generate_music"));
    }

    #[test]
    fn each_switch_turns_its_families_off_and_on() {
        let (_dir, db) = db();
        save(&db, "sandboxEnabled", json!(false));
        save(&db, "screenCaptureEnabled", json!(true));
        save(&db, "videoEditingEnabled", json!(true));
        save(&db, "notebooksTab", json!(false));
        save(&db, "cameras", json!([{ "id": "front-door" }]));
        let mut off = families_switched_off(&db, None);
        off.sort_unstable();
        assert_eq!(off, ["notebooks", "python"]);
    }
}
