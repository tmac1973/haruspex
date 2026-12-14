//! The step limit a Chat, Code or Shell turn runs with when its request names
//! none: the tab's own setting (Settings → Chat, Code or Shell → Max steps),
//! read the way the window reads it (`src/lib/stores/settings/defaults.ts`).

use serde_json::Value;

use super::{get_section_value, sections::SettingsSection};
use crate::db::InstanceDb;

/// The bounds the window holds a step limit to (`MIN_MAX_ITERATIONS`,
/// `MAX_MAX_ITERATIONS`), loosened below so a caller may ask for one step.
const MAX_STEPS: u32 = 500;

/// A tab's step-limit setting: where it is kept, and its defaults.
#[derive(Clone, Copy, Debug)]
pub struct StepLimitSetting {
    pub section: SettingsSection,
    /// The switch: when it is off, the tab's turns have no limit.
    pub enabled_key: &'static str,
    pub enabled_default: bool,
    pub value_key: &'static str,
    pub value_default: u32,
}

pub const CHAT_STEP_LIMIT: StepLimitSetting = StepLimitSetting {
    section: SettingsSection::Ui,
    enabled_key: "chatMaxIterationsEnabled",
    enabled_default: true,
    value_key: "chatMaxIterations",
    value_default: 15,
};

pub const CODE_STEP_LIMIT: StepLimitSetting = StepLimitSetting {
    section: SettingsSection::Code,
    enabled_key: "codeMaxIterationsEnabled",
    enabled_default: false,
    value_key: "codeMaxIterations",
    value_default: 40,
};

pub const SHELL_STEP_LIMIT: StepLimitSetting = StepLimitSetting {
    section: SettingsSection::Shell,
    enabled_key: "shellMaxIterationsEnabled",
    enabled_default: false,
    value_key: "shellMaxIterations",
    value_default: 40,
};

/// A step limit a request names, held to the bounds the window allows.
pub fn clamp_step_limit(steps: u32) -> u32 {
    steps.clamp(1, MAX_STEPS)
}

/// The limit `setting` gives, from its section's saved JSON: `None` when the
/// switch is off (no limit).
pub fn step_limit_from(section: Option<&Value>, setting: StepLimitSetting) -> Option<u32> {
    let enabled = section
        .and_then(|v| v.get(setting.enabled_key))
        .and_then(Value::as_bool)
        .unwrap_or(setting.enabled_default);
    if !enabled {
        return None;
    }
    let steps = section
        .and_then(|v| v.get(setting.value_key))
        .and_then(Value::as_u64)
        .map_or(setting.value_default, |n| {
            n.min(u64::from(MAX_STEPS)) as u32
        });
    Some(clamp_step_limit(steps))
}

/// The limit `setting` gives, as saved in `db`.
pub fn step_limit(db: &InstanceDb, setting: StepLimitSetting) -> Option<u32> {
    let section = get_section_value(db, setting.section).ok().flatten();
    step_limit_from(section.as_ref(), setting)
}

/// The limit `setting` gives as `user` set it (`settings::personal`).
pub fn step_limit_for(
    db: &InstanceDb,
    user: &crate::db::UserDb,
    setting: StepLimitSetting,
) -> Option<u32> {
    let section = super::personal::get_section_value_for(db, user, setting.section)
        .ok()
        .flatten();
    step_limit_from(section.as_ref(), setting)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_limit_switched_off_is_no_limit() {
        let saved = json!({ "codeMaxIterationsEnabled": false, "codeMaxIterations": 12 });
        assert_eq!(step_limit_from(Some(&saved), CODE_STEP_LIMIT), None);
    }

    #[test]
    fn a_limit_switched_on_is_the_saved_value() {
        let saved = json!({ "codeMaxIterationsEnabled": true, "codeMaxIterations": 12 });
        assert_eq!(step_limit_from(Some(&saved), CODE_STEP_LIMIT), Some(12));
    }

    #[test]
    fn nothing_saved_takes_the_windows_defaults() {
        assert_eq!(step_limit_from(None, CODE_STEP_LIMIT), None);
        assert_eq!(step_limit_from(None, SHELL_STEP_LIMIT), None);
        assert_eq!(step_limit_from(None, CHAT_STEP_LIMIT), Some(15));
        let on = json!({ "shellMaxIterationsEnabled": true });
        assert_eq!(step_limit_from(Some(&on), SHELL_STEP_LIMIT), Some(40));
    }

    #[test]
    fn a_saved_value_is_held_to_the_bounds() {
        let saved = json!({ "chatMaxIterations": 90_000 });
        assert_eq!(step_limit_from(Some(&saved), CHAT_STEP_LIMIT), Some(500));
        assert_eq!(clamp_step_limit(0), 1);
    }
}
