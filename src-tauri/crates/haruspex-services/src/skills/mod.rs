//! The skills Haruspex ships (`shipped`), seeded into the data folder's
//! `skills/` at start, and finding skills on disk (`discover`, `catalog`).

pub mod catalog;
pub mod discover;
pub mod parse;
pub mod shipped;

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
}
