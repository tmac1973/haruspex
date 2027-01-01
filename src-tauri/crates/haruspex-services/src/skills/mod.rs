//! The skills Haruspex ships (`shipped`), seeded into the data folder's
//! `skills/` at start, and what a repo would bring to a turn (`project`,
//! `agents_md`). Reading skills is core's (`haruspex_core::skills`).

pub mod agents_md;
pub mod project;
pub mod shipped;

pub use haruspex_core::skills::{catalog, discover, parse};

use std::path::{Path, PathBuf};

/// `<data>/skills`, made if it isn't there.
pub fn user_skills_dir_in(data_dir: &Path) -> PathBuf {
    let dir = data_dir.join("skills");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// `<data>/shipped-skills.json`, the record of what was copied in.
pub fn shipped_record_in(data_dir: &Path) -> PathBuf {
    data_dir.join("shipped-skills.json")
}

/// Copy the skills this build ships into `<data>/skills`, at startup.
/// Problems are logged; a skill that can't be copied never stops the start.
pub fn seed_shipped_in(data_dir: &Path) {
    let (user, record) = (user_skills_dir_in(data_dir), shipped_record_in(data_dir));
    for e in shipped::seed(&user, &record, shipped::SHIPPED) {
        log::warn!("shipped skill not copied: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn a_fresh_data_folder_gets_every_shipped_skill() {
        let data = temp_dir("seed_shipped");
        seed_shipped_in(&data);
        assert!(!shipped::SHIPPED.is_empty());
        for (path, _) in shipped::SHIPPED {
            assert!(
                data.join("skills").join(path).is_file(),
                "{path} is missing"
            );
        }
        assert!(shipped_record_in(&data).is_file());
    }

    #[test]
    fn init_ships_on_disk_and_only_for_code_mode() {
        let base = temp_dir("shipped_init");
        let record = base.join("shipped-skills.json");
        let user = base.join("skills");
        std::fs::create_dir_all(&user).unwrap();
        assert!(shipped::seed(&user, &record, shipped::SHIPPED).is_empty());
        let roots = [discover::Root {
            source: catalog::SkillSource::User,
            dir: user,
        }];
        let all = discover::discover(&roots, catalog::BUILTINS);
        let init = catalog::SkillSummary::from(discover::find(&all, "init").expect("init"));
        assert_eq!(init.source, catalog::SkillSource::User);
        assert!(init.code_mode_only);
        assert!(!init.for_guided_planning);
        let plan = catalog::SkillSummary::from(discover::find(&all, "plan-2d-game").unwrap());
        assert!(!plan.code_mode_only);
        assert!(plan.for_guided_planning);
        assert!(plan.needs.is_empty());
        let fix = catalog::SkillSummary::from(discover::find(&all, "fix-picture").unwrap());
        assert_eq!(fix.needs, vec![catalog::SkillNeed::Image]);
        assert!(fix.warnings.is_empty(), "{:?}", fix.warnings);
        assert!(!fix.code_mode_only);
    }
}
