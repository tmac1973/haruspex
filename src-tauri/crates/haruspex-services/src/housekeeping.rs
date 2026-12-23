//! What each start clears away, on the desktop and on the server: old
//! notebook Trash, and the files that nothing refers to any more.

use crate::db::UserDb;
use crate::{audio_cache, image_cache, notebook_files};
use log::warn;
use std::path::Path;

/// Clear away what one user no longer has a use for: `db` is their tables
/// and `data_dir` the folder their files are in.
///
/// Run it before anything else writes there. A file is kept before its row
/// is, so one being saved at that moment would look like a leftover. A step
/// that fails is logged and the rest still run.
pub fn run(db: &UserDb, data_dir: &Path, now_ms: i64) {
    let step = |what: &str, done: Result<(), String>| {
        if let Err(e) = done {
            warn!("{what} failed: {e}");
        }
    };
    // Trash first: what it lets go of is then free for the sweeps.
    step("notebook trash purge", db.purge_notebook_trash(now_ms));
    step(
        "notebook file sweep",
        notebook_files::dir(data_dir).and_then(|dir| notebook_files::sweep(db, &dir)),
    );
    step(
        "notebook work folder sweep",
        notebook_files::work::root_in(data_dir)
            .and_then(|root| notebook_files::work::sweep(db, &root)),
    );
    step(
        "image cache sweep",
        image_cache::cache_dir_in(data_dir).and_then(|dir| image_cache::sweep_orphans(db, &dir)),
    );
    step(
        "audio cache sweep",
        audio_cache::cache_dir_in(data_dir)
            .and_then(|dir| audio_cache::sweep_orphans(db, &dir, now_ms)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{InstanceDb, NewCard};
    use crate::image_cache::store_generated;
    use crate::test_util::temp_dir;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    #[test]
    fn trash_goes_after_30_days_with_its_files_and_nothing_sooner() {
        let data = temp_dir("housekeeping-trash");
        let db = InstanceDb::open_in_memory().user();
        let files = notebook_files::dir(&data).unwrap();
        let mut kept = Vec::new();
        for title in ["trashed", "live"] {
            let nb = db.notebook_create(title, &[]).unwrap();
            let hash = notebook_files::store_bytes(&files, title.as_bytes()).unwrap();
            let card = NewCard {
                kind: "attachment".into(),
                title: String::new(),
                body: String::new(),
                meta: format!(r#"{{"hash":"{hash}","mime":"text/plain"}}"#),
                rows: None,
            };
            db.notebook_card_add(&nb.id, None, &card, r#"{"kind":"user"}"#)
                .unwrap();
            let work = notebook_files::work::root_in(&data).unwrap();
            let work = notebook_files::work::dir_for(&work, &nb.id).unwrap();
            if title == "trashed" {
                db.notebook_set_deleted(&nb.id, true).unwrap();
            }
            kept.push((files.join(hash), work));
        }
        let now = haruspex_core::time_util::now_ms();
        let in_trash = || db.notebook_trash_list().unwrap().notebooks.len();

        run(&db, &data, now + 29 * DAY);
        assert_eq!(in_trash(), 1);
        assert!(kept
            .iter()
            .all(|(file, work)| file.exists() && work.exists()));

        run(&db, &data, now + 31 * DAY);
        assert_eq!(in_trash(), 0);
        assert!(!kept[0].0.exists() && !kept[0].1.exists());
        assert!(kept[1].0.exists() && kept[1].1.exists());
    }

    #[test]
    fn pictures_go_with_their_chat_but_not_while_a_message_names_them() {
        let data = temp_dir("housekeeping-pictures");
        let db = InstanceDb::open_in_memory().user();
        let dir = image_cache::cache_dir_in(&data).unwrap();
        let store = |bytes: &[u8], chat: Option<&str>| {
            store_generated(&db, &dir, bytes, "image/png".into(), 1, 1, chat).unwrap()
        };
        db.create_conversation("gone", "Gone").unwrap();
        db.create_conversation("open", "Open").unwrap();
        let of_gone = store(b"one", Some("gone"));
        let of_open = store(b"two", Some("open"));
        // Sent from a browser: named in the message, with no link yet.
        let unlinked = store(b"three", None);
        let text = format!("look ![](haruspex-img://localhost/{unlinked})");
        db.save_message("open", "user", &text, None, None, None)
            .unwrap();
        db.delete_conversation("gone").unwrap();

        run(&db, &data, haruspex_core::time_util::now_ms());
        assert!(!dir.join(of_gone).exists());
        assert!(dir.join(of_open).exists());
        assert!(dir.join(&unlinked).exists());
        assert!(db.image_by_hash(&unlinked).unwrap().is_some());

        db.delete_conversation("open").unwrap();
        run(&db, &data, haruspex_core::time_util::now_ms());
        assert!(!dir.join(unlinked).exists());
    }
}
