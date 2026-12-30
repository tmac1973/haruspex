//! Which tables a file fills (#1782). Every file has the whole schema; the
//! instance's file fills only [`INSTANCE_TABLES`], and each server user's
//! file (`users/<id>/haruspex.db`) only [`USER_TABLES`]. The desktop's one
//! file fills both.

use super::*;

/// The instance's own tables: its settings, users and their sign-ins, the
/// audit log, the search statistics, the cameras' events, the peers' lists,
/// and who owns which App Toolchest app.
pub const INSTANCE_TABLES: &[&str] = &[
    "app_settings",
    "audit_log",
    "camera_events",
    "camera_events_fts",
    "deploy_cleanups",
    "deploy_owners",
    "peer_lists",
    "search_stats_daily",
    "search_stats_daily_globals",
    "search_stats_engines",
    "search_stats_globals",
    "user_logins",
    "users",
];

/// A user's tables: their chats, Code sessions, pictures and sounds, jobs
/// and runs, Home cards, notebooks, memories, saved prompts, background
/// tasks, and email and GitHub requests.
pub const USER_TABLES: &[&str] = &[
    "audio",
    "background_tasks",
    "code_checkpoints",
    "code_file_notices",
    "code_session_audio",
    "code_session_images",
    "code_session_prs",
    "code_sessions",
    "conversation_audio",
    "conversation_images",
    "conversations",
    "deploy_targets",
    "email_requests",
    "github_request_cursors",
    "github_requests",
    "home_cards",
    "image_urls",
    "images",
    "job_run_steps",
    "job_runs",
    "job_steps",
    "jobs",
    "memories",
    "messages",
    "messages_fts",
    "notebook_cards",
    "notebook_embeddings",
    "notebook_link_status",
    "notebook_revisions",
    "notebook_rows",
    "notebook_tags",
    "notebooks",
    "notebooks_fts",
    "prompt_catalog",
];

/// Full-text indexes over another table's rows: emptied with `delete-all`
/// once that table is, never row by row.
const EXTERNAL_INDEXES: &[&str] = &["camera_events_fts"];

impl InstanceDb {
    /// Write a copy of the whole file to `dest`, which must not exist yet.
    pub(crate) fn copy_into(&self, dest: &Path) -> Result<(), String> {
        let dest = dest
            .to_str()
            .ok_or_else(|| format!("{} is not a path SQLite can take", dest.display()))?;
        self.conn()
            .execute("VACUUM INTO ?1", [dest])
            .map(|_| ())
            .map_err(|e| format!("Copying the database failed: {e}"))
    }

    /// Empty `tables` (from the lists above) in one transaction.
    pub(crate) fn clear_tables(&self, tables: &[&str]) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("Emptying the moved tables failed: {e}");
        let mut conn = self.conn();
        // Every table that points at another goes too, so the order of the
        // deletes doesn't matter; the check is back on when they are done.
        conn.execute_batch("PRAGMA foreign_keys=OFF;")
            .map_err(fail)?;
        let cleared = (|| {
            let tx = conn.transaction()?;
            let (indexes, rows): (Vec<&str>, Vec<&str>) =
                tables.iter().partition(|t| EXTERNAL_INDEXES.contains(t));
            for table in rows {
                tx.execute(&format!("DELETE FROM \"{table}\""), [])?;
            }
            for index in indexes {
                tx.execute(
                    &format!("INSERT INTO \"{index}\"(\"{index}\") VALUES('delete-all')"),
                    [],
                )?;
            }
            tx.commit()
        })();
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(fail)?;
        cleared.map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tables a fresh file has, less SQLite's own and the full-text
    /// indexes' storage.
    fn tables(db: &InstanceDb) -> Vec<String> {
        let conn = db.conn();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let shadow = ["_config", "_content", "_data", "_docsize", "_idx"];
        names
            .into_iter()
            .filter(|n| !n.starts_with("sqlite_"))
            .filter(|n| !(n.contains("_fts_") && shadow.iter().any(|s| n.ends_with(s))))
            .collect()
    }

    #[test]
    fn every_table_is_the_instances_or_a_users() {
        let db = InstanceDb::open_in_memory();
        for table in tables(&db) {
            let instance = INSTANCE_TABLES.contains(&table.as_str());
            let user = USER_TABLES.contains(&table.as_str());
            assert!(
                instance != user,
                "{table} must be in exactly one of INSTANCE_TABLES and USER_TABLES"
            );
        }
        for listed in INSTANCE_TABLES.iter().chain(USER_TABLES) {
            assert!(
                tables(&db).iter().any(|t| t == listed),
                "{listed} is listed but not in the schema"
            );
        }
    }

    #[test]
    fn a_copy_keeps_everything_and_clearing_empties_only_the_named_tables() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("haruspex.db")).unwrap();
        db.user().create_conversation("c1", "Hello").unwrap();
        db.user()
            .save_message("c1", "user", "find the needle", None, None, None)
            .unwrap();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Ui,
            &serde_json::json!({ "theme": "dark" }),
        )
        .unwrap();

        let copy_path = dir.path().join("copy.db");
        db.copy_into(&copy_path).unwrap();
        let copy = InstanceDb::open(&copy_path).unwrap();
        assert_eq!(copy.user().list_conversations().unwrap().len(), 1);

        copy.clear_tables(INSTANCE_TABLES).unwrap();
        assert!(
            crate::settings::get_section_value(&copy, crate::settings::SettingsSection::Ui)
                .unwrap()
                .is_none()
        );
        assert_eq!(copy.user().list_conversations().unwrap().len(), 1);

        db.clear_tables(USER_TABLES).unwrap();
        assert!(db.user().list_conversations().unwrap().is_empty());
        assert!(db.user().search_conversations("needle").unwrap().is_empty());
        assert!(
            crate::settings::get_section_value(&db, crate::settings::SettingsSection::Ui)
                .unwrap()
                .is_some()
        );
    }
}
