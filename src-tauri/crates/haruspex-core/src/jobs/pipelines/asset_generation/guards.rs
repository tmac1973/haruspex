//! The small judgements both generation paths make about a path or an
//! error. Ports `src/lib/agent/jobs/types/asset-generation/guards.ts`.
//!
//! Shared by the single-image loop and the sheet loop, so the two cannot
//! disagree about what is worth a retry or what leaves the working folder.
//! `keepBest` is not here: it writes a file, so it belongs with the stage
//! that does the writing.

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

#[cfg(test)]
mod tests {
    use super::*;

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
