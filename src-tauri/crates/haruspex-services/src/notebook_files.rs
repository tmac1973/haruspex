//! The files notebooks keep, as a server reads them: the store is core's
//! (`haruspex_core::notebook_files`); this adds the lookup by hash, the
//! sweep, keeping an upload, and reading a spreadsheet's sheets for import.
//! The app's `notebook_files` adds its scheme and commands.

pub use haruspex_core::notebook_files::*;

pub mod backup;
pub mod work;

use crate::blob_cache;
use crate::db::UserDb;
use axum::http::StatusCode;
use log::warn;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Rows read from one sheet on import (a table holds 5,000).
const MAX_IMPORT_ROWS: usize = 5000;

/// A kept file's type and bytes, by an already validated hash, from the
/// store at `dir`.
pub fn load_in(db: &UserDb, dir: &Path, hash: &str) -> Result<(String, Vec<u8>), StatusCode> {
    let mime = match db.notebook_file_mime(hash) {
        Ok(Some(m)) => m,
        Ok(None) => return Err(StatusCode::NOT_FOUND),
        Err(e) => {
            warn!("notebook file lookup failed for {hash}: {e}");
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let bytes = std::fs::read(dir.join(hash)).map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((mime, bytes))
}

/// Remove files nothing refers to any more. Run after the Trash purge.
pub fn sweep(db: &UserDb, dir: &Path) -> Result<(), String> {
    blob_cache::remove_strays(dir, &db.notebook_referenced_hashes()?, "notebook file");
    Ok(())
}

/// Keep `bytes` a browser sent for a picture or file card, typed by `mime`
/// or else by its name.
pub fn keep_upload(dir: &Path, name: &str, mime: &str, bytes: &[u8]) -> Result<StoredFile, String> {
    let hash = store_bytes(dir, bytes)?;
    let mime = if mime.trim().is_empty() {
        mime_for_name(name).to_string()
    } else {
        mime.to_string()
    };
    Ok(StoredFile {
        hash,
        name: name.to_string(),
        mime,
        size: bytes.len() as u64,
    })
}

/// One sheet of an imported spreadsheet: its name and its cells as text.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ImportedSheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

/// Every sheet of a spreadsheet (.xlsx, .xls, .ods) as rows of text.
pub fn read_sheets(path: &std::path::Path) -> Result<Vec<ImportedSheet>, String> {
    let workbook = calamine::open_workbook_auto(path)
        .map_err(|e| format!("Couldn't open the spreadsheet: {e}"))?;
    sheets_of(workbook)
}

/// [`read_sheets`] for a spreadsheet a browser uploaded.
pub fn read_sheets_from_bytes(bytes: Vec<u8>) -> Result<Vec<ImportedSheet>, String> {
    let workbook = calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes))
        .map_err(|e| format!("Couldn't open the spreadsheet: {e}"))?;
    sheets_of(workbook)
}

fn sheets_of<RS: std::io::Read + std::io::Seek>(
    mut workbook: calamine::Sheets<RS>,
) -> Result<Vec<ImportedSheet>, String> {
    use calamine::{Data, Reader};
    let mut sheets = Vec::new();
    for name in workbook.sheet_names().to_vec() {
        let Ok(range) = workbook.worksheet_range(&name) else {
            continue;
        };
        let rows: Vec<Vec<String>> = range
            .rows()
            .take(MAX_IMPORT_ROWS + 1)
            .map(|row| {
                row.iter()
                    .map(|cell| match cell {
                        Data::Empty => String::new(),
                        Data::String(s) => s.clone(),
                        Data::Float(f) => f.to_string(),
                        Data::Int(i) => i.to_string(),
                        Data::Bool(b) => b.to_string(),
                        Data::DateTime(dt) => dt.to_string(),
                        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
                        Data::Error(e) => format!("#ERR:{e:?}"),
                    })
                    .collect()
            })
            .filter(|r: &Vec<String>| r.iter().any(|c| !c.is_empty()))
            .collect();
        if !rows.is_empty() {
            sheets.push(ImportedSheet { name, rows });
        }
    }
    Ok(sheets)
}

/// Embed up to `limit` changed cards with the model in `embed_dir`; returns
/// how many still wait.
pub async fn embed_pending(db: &UserDb, embed_dir: PathBuf, limit: i64) -> Result<i64, String> {
    let db = db.clone();
    let dir = embed_dir;
    tokio::task::spawn_blocking(move || {
        if !crate::memory::embedder::model_present(&dir) {
            return Err("The embedding model isn't downloaded.".to_string());
        }
        let embed = |t: &[String]| crate::memory::embedder::embed(&dir, t);
        db.notebook_embed_pending(
            &embed,
            crate::memory::embedder::EMBEDDING_MODEL_NAME,
            limit.clamp(1, 64) as usize,
        )
        .map(|n| n as i64)
    })
    .await
    .map_err(|e| format!("embed task panicked: {e}"))?
}

/// Semantic search's state, for Settings → Notebooks.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct NotebookSemanticStatus {
    pub model_present: bool,
    #[ts(type = "number")]
    pub pending: i64,
}

/// Whether the model in `embed_dir` is there, and how many cards wait.
pub async fn semantic_status(
    db: &UserDb,
    embed_dir: PathBuf,
) -> Result<NotebookSemanticStatus, String> {
    let db = db.clone();
    let dir = embed_dir;
    tokio::task::spawn_blocking(move || {
        Ok(NotebookSemanticStatus {
            model_present: crate::memory::embedder::model_present(&dir),
            pending: db
                .notebook_embed_pending_count(crate::memory::embedder::EMBEDDING_MODEL_NAME)?
                as i64,
        })
    })
    .await
    .map_err(|e| format!("status task panicked: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn reads_every_non_empty_sheet() {
        use rust_xlsxwriter::Workbook;
        let dir = temp_dir("nb-import-xlsx");
        let path = dir.join("book.xlsx");
        let mut wb = Workbook::new();
        let a = wb.add_worksheet().set_name("Prices").unwrap();
        a.write_string(0, 0, "Name").unwrap();
        a.write_string(0, 1, "Price").unwrap();
        a.write_string(1, 0, "JBL").unwrap();
        a.write_number(1, 1, 129.5).unwrap();
        wb.add_worksheet().set_name("Empty").unwrap();
        let c = wb.add_worksheet().set_name("Notes").unwrap();
        c.write_string(0, 0, "hello").unwrap();
        wb.save(&path).unwrap();

        let sheets = read_sheets(&path).unwrap();
        assert_eq!(
            sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["Prices", "Notes"]
        );
        assert_eq!(
            sheets[0].rows[1],
            vec!["JBL".to_string(), "129.5".to_string()]
        );

        // The same workbook as a browser uploads it: bytes, no path.
        let from_bytes = read_sheets_from_bytes(std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(from_bytes[0].rows, sheets[0].rows);
        assert_eq!(from_bytes.len(), 2);
        assert!(read_sheets_from_bytes(b"not a spreadsheet".to_vec()).is_err());
    }
}
