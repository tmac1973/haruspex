//! The run's file access for model files: bytes in and out of the working
//! folder. Ports `src/lib/agent/jobs/types/model-generation/io.ts`.
//!
//! In the window these go through the sandboxed commands `check_3d` uses
//! (`fs_read_bytes`, `fs_write_bytes`) and record each file the run made
//! (`trackWrite`), so it can be deleted or moved later. Here reads resolve
//! with the native tools' path rules (`resolve_path`), and writes go through
//! the asset job's [`write_in_workdir`], which refuses a path that leaves the
//! working folder, makes the folders it needs, and records a file it makes
//! as the run's (`tools::created_files::in_run`).
//!
//! `modelLoadIo` is not here: it is what the window's judge reads with, and
//! the judge is a host's ([`super::attempts::ModelJudge`]).

use std::path::Path;

use base64::alphabet::STANDARD;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine as _;

use crate::jobs::pipelines::asset_generation::guards::write_in_workdir;
use crate::tools::native::fs::resolve_path;

/// Read `rel` in the working folder.
pub async fn read_model_bytes(workdir: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let path = resolve_path(rel, Some(workdir))?;
    tokio::fs::read(&path)
        .await
        .map_err(|e| format!("Could not read {rel}: {e}"))
}

/// Write bytes to `rel`, replacing what is there and making its folders
/// (`writeModelBytes`).
pub async fn write_model_bytes(workdir: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    write_in_workdir(workdir, rel, bytes).await
}

/// `atob`'s base64: padding optional, stray low bits allowed.
const ATOB: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// The bytes of a base64 `data:` URL, or `None` for anything else
/// (`dataUrlBytes`).
pub fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (mime, b64) = rest.split_once(";base64,")?;
    if mime.contains(';') || mime.contains(',') {
        return None;
    }
    // `atob` skips ASCII whitespace.
    let clean: String = b64
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r'))
        .collect();
    ATOB.decode(clean).ok()
}

/// Write a PNG data URL (a render sheet) as a file (`writeSheetPng`). False
/// when it is not one.
pub async fn write_sheet_png(workdir: &Path, rel: &str, data_url: &str) -> Result<bool, String> {
    let Some(bytes) = data_url_bytes(data_url) else {
        return Ok(false);
    };
    write_model_bytes(workdir, rel, &bytes).await?;
    Ok(true)
}

/// Whether `rel` exists and can be read (`modelFileExists`).
pub async fn model_file_exists(workdir: &Path, rel: &str) -> bool {
    read_model_bytes(workdir, rel).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_base64_data_url_and_nothing_else() {
        assert_eq!(
            data_url_bytes("data:image/png;base64,AQID"),
            Some(vec![1, 2, 3])
        );
        assert_eq!(data_url_bytes("data:;base64,AQI"), Some(vec![1, 2]));
        assert_eq!(
            data_url_bytes("data:image/png;base64,AQ\nID"),
            Some(vec![1, 2, 3])
        );
        assert_eq!(data_url_bytes("data:image/png,AQID"), None);
        assert_eq!(data_url_bytes("data:image/png;charset=x;base64,AQID"), None);
        assert_eq!(data_url_bytes("data:image/png;base64,A"), None);
        assert_eq!(data_url_bytes("http://x/a.png"), None);
    }

    #[tokio::test]
    async fn writes_and_reads_back_in_the_working_folder() {
        let dir = tempfile::tempdir().unwrap();
        write_model_bytes(dir.path(), "assets/m/a.glb", &[1, 2])
            .await
            .unwrap();
        assert_eq!(
            read_model_bytes(dir.path(), "assets/m/a.glb")
                .await
                .unwrap(),
            vec![1, 2]
        );
        assert!(model_file_exists(dir.path(), "assets/m/a.glb").await);
        assert!(!model_file_exists(dir.path(), "assets/m/b.glb").await);
        assert!(write_model_bytes(dir.path(), "../x.glb", &[1])
            .await
            .is_err());
    }

    #[tokio::test]
    async fn writes_a_sheet_only_from_a_data_url() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            write_sheet_png(dir.path(), "s.png", "data:image/png;base64,AQID")
                .await
                .unwrap()
        );
        assert_eq!(std::fs::read(dir.path().join("s.png")).unwrap(), [1, 2, 3]);
        assert!(!write_sheet_png(dir.path(), "t.png", "nope").await.unwrap());
        assert!(!dir.path().join("t.png").exists());
    }
}
