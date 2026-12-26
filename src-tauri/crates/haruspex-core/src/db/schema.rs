//! The database's schema version, kept in SQLite's `user_version`.
//!
//! `InstanceDb::migrate` still brings any older file up to date by looking at
//! what is there (`CREATE … IF NOT EXISTS`, ALTERs whose "duplicate column"
//! errors are ignored). The version adds what that can't do on its own:
//!
//! - **A downgrade guard.** A file written by a newer Haruspex is refused,
//!   so an older build never runs its migrations over tables it doesn't
//!   know, or loses what the newer one wrote.
//! - **A backup before each upgrade.** When the file is older than this
//!   build, it is copied to `backups/` next to it before anything changes.
//!
//! Every change to the schema bumps [`SCHEMA_VERSION`]. A test holds the two
//! together: it compares a fresh database's schema with `schema/v<N>.sql`,
//! and refuses to rewrite the snapshot of a version that already has one.

use std::path::{Path, PathBuf};

use log::{info, warn};
use rusqlite::Connection;

/// The schema this build writes. Bump it with every change to
/// `InstanceDb::migrate`, then run
/// `UPDATE_SCHEMA_SNAPSHOT=1 cargo test -p haruspex-core schema_snapshot`.
pub const SCHEMA_VERSION: i64 = 10;

/// How many pre-upgrade copies to keep in `backups/`.
const KEEP_BACKUPS: usize = 3;

/// The name every pre-upgrade copy starts with.
const BACKUP_PREFIX: &str = "haruspex-db-v";

/// What `user_version` says, 0 for a file from before it was kept.
pub(crate) fn stored_version(conn: &Connection) -> Result<i64, String> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| format!("Failed to read the database's schema version: {e}"))
}

pub(crate) fn set_version(conn: &Connection) -> Result<(), String> {
    // A pragma takes no bound parameters; the value is our own constant.
    conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
        .map_err(|e| format!("Failed to record the database's schema version: {e}"))
}

/// True when the file holds none of our tables yet (a new install).
pub(crate) fn is_empty(conn: &Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n == 0)
    .map_err(|e| format!("Failed to read the database: {e}"))
}

/// The refusal for a file a newer Haruspex wrote.
pub(crate) fn newer_than_this_build(found: i64, db_path: &Path) -> String {
    format!(
        "The database at {} was last used by a newer version of Haruspex \
         (schema {found}; this version reads up to {SCHEMA_VERSION}). \
         Install that version again, or restore a copy from the backups folder next to it.",
        db_path.display()
    )
}

/// Copy the database to `backups/haruspex-db-v<found>-<time>.db` beside it,
/// before an upgrade changes it, and keep only the newest few.
///
/// `VACUUM INTO` writes a consistent, compacted copy while the connection is
/// open, WAL included. A failure stops the upgrade: the file stays as it was
/// and the reason (usually a full disk) goes back to the caller.
pub(crate) fn back_up_before_upgrade(
    conn: &Connection,
    db_path: &Path,
    found: i64,
) -> Result<PathBuf, String> {
    let dir = backups_dir(db_path);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut dest = dir.join(format!("{BACKUP_PREFIX}{found}-{stamp}.db"));
    let mut n = 1;
    while dest.exists() {
        dest = dir.join(format!("{BACKUP_PREFIX}{found}-{stamp}-{n}.db"));
        n += 1;
    }
    let dest_str = dest
        .to_str()
        .ok_or_else(|| format!("Backup path is not valid UTF-8: {}", dest.display()))?;
    conn.execute("VACUUM INTO ?1", [dest_str]).map_err(|e| {
        let _ = std::fs::remove_file(&dest);
        format!(
            "Could not back up the database before upgrading it, so it was left as it was \
             (is the disk full?): {e}"
        )
    })?;
    info!(
        "[db] backed up schema {found} to {} before upgrading to {SCHEMA_VERSION}",
        dest.display()
    );
    prune_backups(&dir);
    Ok(dest)
}

/// Where the pre-upgrade copies go: `backups/` next to the database.
pub fn backups_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

fn prune_backups(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut ours: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(BACKUP_PREFIX) && name.ends_with(".db")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    ours.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (_, old) in ours.into_iter().skip(KEEP_BACKUPS) {
        if let Err(e) = std::fs::remove_file(&old) {
            warn!("[db] could not remove old backup {}: {e}", old.display());
        }
    }
}

/// The schema as text, one statement a line, for the snapshot test: every
/// table, index, trigger and view, sorted, comments dropped and whitespace
/// collapsed so layout changes don't count.
#[cfg(test)]
pub(crate) fn dump(conn: &Connection) -> Result<String, String> {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, sql FROM sqlite_master \
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' \
             ORDER BY type, name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = String::new();
    for row in rows {
        let (kind, name, sql) = row.map_err(|e| e.to_string())?;
        out.push_str(&format!("{kind} {name}: {}\n", normalize(&sql)));
    }
    Ok(out)
}

#[cfg(test)]
fn normalize(sql: &str) -> String {
    let no_comments: Vec<&str> = sql
        .lines()
        .map(|line| match line.find("--") {
            Some(i) => &line[..i],
            None => line,
        })
        .collect();
    no_comments
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;

    fn snapshot_path(version: i64) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/db/schema")
            .join(format!("v{version}.sql"))
    }

    #[test]
    fn schema_snapshot_matches_the_version() {
        let db = InstanceDb::open_in_memory();
        let now = db.with_conn(dump).unwrap();
        let path = snapshot_path(SCHEMA_VERSION);
        let saved = std::fs::read_to_string(&path).ok();
        if std::env::var_os("UPDATE_SCHEMA_SNAPSHOT").is_some() {
            if let Some(saved) = &saved {
                assert_eq!(
                    saved, &now,
                    "schema {SCHEMA_VERSION} already has a snapshot and the schema changed: \
                     bump SCHEMA_VERSION in db/schema.rs, then run this again"
                );
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &now).unwrap();
            return;
        }
        let saved = saved.unwrap_or_else(|| {
            panic!(
                "no snapshot for schema {SCHEMA_VERSION}: run \
                 UPDATE_SCHEMA_SNAPSHOT=1 cargo test -p haruspex-core schema_snapshot"
            )
        });
        assert_eq!(
            saved, now,
            "the schema changed: bump SCHEMA_VERSION in db/schema.rs, then run \
             UPDATE_SCHEMA_SNAPSHOT=1 cargo test -p haruspex-core schema_snapshot"
        );
    }

    #[test]
    fn a_new_database_records_this_version_and_makes_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haruspex.db");
        let db = InstanceDb::open(&path).unwrap();
        assert_eq!(db.with_conn(stored_version).unwrap(), SCHEMA_VERSION);
        assert!(!backups_dir(&path).exists());
    }

    #[test]
    fn an_older_database_is_backed_up_then_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haruspex.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversations (id TEXT PRIMARY KEY, title TEXT NOT NULL,
                     created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 INSERT INTO conversations VALUES ('c1', 'Kept', 1, 1);",
            )
            .unwrap();
        }
        let db = InstanceDb::open(&path).unwrap();
        assert_eq!(db.with_conn(stored_version).unwrap(), SCHEMA_VERSION);
        let backups: Vec<_> = std::fs::read_dir(backups_dir(&path))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(backups.len(), 1);
        let name = backups[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("haruspex-db-v0-"), "{name}");
        let copy = Connection::open(&backups[0]).unwrap();
        let title: String = copy
            .query_row("SELECT title FROM conversations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Kept");
        assert_eq!(stored_version(&copy).unwrap(), 0);
    }

    #[test]
    fn a_current_database_opens_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haruspex.db");
        drop(InstanceDb::open(&path).unwrap());
        drop(InstanceDb::open(&path).unwrap());
        assert!(!backups_dir(&path).exists());
    }

    #[test]
    fn a_database_from_a_newer_version_is_refused_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("haruspex.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE from_the_future (x INTEGER);
                 PRAGMA user_version = {};",
                SCHEMA_VERSION + 1
            ))
            .unwrap();
        }
        let err = InstanceDb::open(&path).err().expect("refused");
        assert!(err.contains("newer version of Haruspex"), "{err}");
        let conn = Connection::open(&path).unwrap();
        assert_eq!(stored_version(&conn).unwrap(), SCHEMA_VERSION + 1);
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'conversations'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0, "no migration ran");
    }

    #[test]
    fn only_the_newest_backups_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let backups = dir.path().join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        for i in 0..5 {
            let p = backups.join(format!("{BACKUP_PREFIX}0-2026010{i}-000000.db"));
            std::fs::write(&p, b"x").unwrap();
            let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        std::fs::write(backups.join("notes.txt"), b"mine").unwrap();
        prune_backups(&backups);
        let mut left: Vec<String> = std::fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                format!("{BACKUP_PREFIX}0-20260102-000000.db"),
                format!("{BACKUP_PREFIX}0-20260103-000000.db"),
                format!("{BACKUP_PREFIX}0-20260104-000000.db"),
                "notes.txt".to_string(),
            ]
        );
    }

    #[test]
    fn layout_and_comments_dont_change_the_dump() {
        assert_eq!(
            normalize("CREATE TABLE t (\n  a INTEGER, -- the a\n  b TEXT\n)"),
            "CREATE TABLE t ( a INTEGER, b TEXT )"
        );
    }
}
