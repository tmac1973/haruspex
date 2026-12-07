//! The small judgements both generation paths make about a path or an
//! error.
//!
//! Shared by the single-image loop and the sheet loop, so the two cannot
//! disagree about what is worth a retry or what leaves the working folder.
//! Both write their files through [`write_in_workdir`].

use std::path::Path;

use crate::job_images::{ImageError, ImageErrorKind};

/// Absolute, drive-lettered, or climbing out of the working folder.
pub use crate::jobs::specs::assets::escapes_workdir;

/// Transient means the backend may come back; permanent means a retry is
/// wasted.
pub fn is_transient(e: &ImageError) -> bool {
    e.kind.is_transient()
}

/// The run was cancelled, not failed.
pub fn is_cancellation(e: &ImageError) -> bool {
    e.kind == ImageErrorKind::Cancelled
}

/// Write `bytes` to `rel` in `workdir`, making the folders it needs. Refuses
/// a path that leaves the working folder. In a job run, a file it makes is
/// recorded as the run's (`created_files::in_run`).
pub async fn write_in_workdir(workdir: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    if escapes_workdir(rel) {
        return Err(format!(
            "The output path {rel} escapes the working directory."
        ));
    }
    let path = workdir.join(rel);
    let failed = |e: std::io::Error| format!("Could not write {rel}: {e}");
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(failed)?;
    }
    crate::tools::created_files::track_run_write(&path, tokio::fs::write(&path, bytes))
        .await
        .map_err(failed)
}

/// Write an entry's best rejected attempt to its `out` path, so the code
/// built on the set has a file to load. False when there was nothing to
/// write or the write failed: the entry is then simply missing, as before.
pub async fn keep_best(workdir: &Path, out: &str, bytes: Option<&[u8]>) -> bool {
    let Some(bytes) = bytes else {
        return false;
    };
    write_in_workdir(workdir, out, bytes).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keep_best_writes_the_bytes_it_is_given() {
        let dir = tempfile::tempdir().unwrap();
        assert!(keep_best(dir.path(), "out/a.png", Some(&[1, 2])).await);
        assert_eq!(std::fs::read(dir.path().join("out/a.png")).unwrap(), [1, 2]);
    }

    #[tokio::test]
    async fn keep_best_says_false_with_nothing_to_write_or_a_failed_write() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!keep_best(dir.path(), "out/a.png", None).await);
        assert!(!dir.path().join("out").exists());
        // A file where the folder should be: the write cannot happen.
        std::fs::write(dir.path().join("out"), b"x").unwrap();
        assert!(!keep_best(dir.path(), "out/a.png", Some(&[1])).await);
    }

    #[tokio::test]
    async fn nothing_is_written_outside_the_working_folder() {
        let dir = tempfile::tempdir().unwrap();
        let e = write_in_workdir(dir.path(), "../x.png", &[1])
            .await
            .unwrap_err();
        assert!(e.contains("escapes"));
    }

    #[test]
    fn only_unreachable_and_timeout_are_worth_a_retry() {
        let e = |kind| ImageError::new(kind, "x");
        assert!(is_transient(&e(ImageErrorKind::Unreachable)));
        assert!(is_transient(&e(ImageErrorKind::Timeout)));
        assert!(!is_transient(&e(ImageErrorKind::Rejected)));
        assert!(!is_transient(&e(ImageErrorKind::Unconfigured)));
        assert!(!is_transient(&e(ImageErrorKind::Cancelled)));
    }

    #[test]
    fn a_cancelled_drawing_is_a_cancellation() {
        assert!(is_cancellation(&ImageError::new(
            ImageErrorKind::Cancelled,
            "x"
        )));
        assert!(!is_cancellation(&ImageError::new(
            ImageErrorKind::Timeout,
            "x"
        )));
    }

    #[test]
    fn paths_outside_the_working_folder_escape() {
        assert!(escapes_workdir("/etc/passwd"));
        assert!(escapes_workdir("C:\\x.png"));
        assert!(escapes_workdir("assets/../../x.png"));
        assert!(!escapes_workdir("assets/generated/sprite/x.png"));
    }
}
