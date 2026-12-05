//! A Video sequence run's own files (the spec, the progress, the report),
//! as opposed to the ones the model writes through its tools. Paths here are
//! relative to the episode folder.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/files.ts` and the parts of
//! `src/lib/agent/jobs/workdirFiles.ts` it uses. Reads are whole files: the
//! runner read-modify-writes some of these, and a cut read written back would
//! drop the tail. A file that can't be read is `None`, as is everything when
//! the job has no working folder. Every write replaces what is there; a
//! write with no working folder fails.
//!
//! The window notes each write as the run's (`trackWrite`), so its files
//! show as made by the job. Core keeps no such record for a job's own files,
//! as the asset and 3D model jobs don't.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::config::in_episode;
use super::progress::{empty_progress, SequenceProgress};
use super::spec::PROGRESS_FILE;
use crate::jobs::pipelines::asset_generation::guards::write_in_workdir;
use crate::tools::native::fs::resolve_path;

/// The run's files in its episode folder (`RunFiles`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunFiles {
    workdir: Option<PathBuf>,
    episode_dir: String,
}

impl RunFiles {
    /// The files of `episode_dir` in the job's working folder (`runFiles`);
    /// `None` or an empty one when the job has none.
    pub fn new(workdir: Option<&Path>, episode_dir: &str) -> Self {
        Self {
            workdir: workdir
                .filter(|w| !w.as_os_str().is_empty())
                .map(Path::to_path_buf),
            episode_dir: episode_dir.to_string(),
        }
    }

    /// The job's working folder, when it has one.
    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_deref()
    }

    /// `rel` in the episode folder, relative to the working folder (`path`).
    pub fn path(&self, rel: &str) -> String {
        in_episode(&self.episode_dir, rel)
    }

    /// `rel` on disk, or `None` when there is no folder or it leaves it.
    fn resolve(&self, rel: &str) -> Option<PathBuf> {
        resolve_path(&self.path(rel), Some(self.workdir.as_deref()?)).ok()
    }

    pub async fn read_text(&self, rel: &str) -> Option<String> {
        tokio::fs::read_to_string(self.resolve(rel)?).await.ok()
    }

    pub async fn read_bytes(&self, rel: &str) -> Option<Vec<u8>> {
        tokio::fs::read(self.resolve(rel)?).await.ok()
    }

    pub async fn exists(&self, rel: &str) -> bool {
        match self.resolve(rel) {
            Some(p) => tokio::fs::try_exists(p).await.unwrap_or(false),
            None => false,
        }
    }

    pub async fn write_text(&self, rel: &str, content: &str) -> Result<(), String> {
        self.write_bytes(rel, content.as_bytes()).await
    }

    pub async fn write_bytes(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        let Some(workdir) = &self.workdir else {
            return Err(format!("No working folder to write {rel} in."));
        };
        write_in_workdir(workdir, &self.path(rel), bytes).await
    }
}

/// The progress an earlier run left, or `None` when there is none or it
/// doesn't read (`readProgress`). Parts a file before them lacks start
/// empty.
pub async fn read_progress(files: &RunFiles) -> Option<SequenceProgress> {
    progress_from_text(&files.read_text(PROGRESS_FILE).await?)
}

/// The progress in a progress file's text, filled out as `readProgress`
/// fills it.
fn progress_from_text(text: &str) -> Option<SequenceProgress> {
    let Value::Object(mut v) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    let hash = v.get("specHash")?.as_str()?.to_string();
    let Value::Object(empty) = serde_json::to_value(empty_progress(hash)).ok()? else {
        return None;
    };
    for (k, fill) in empty {
        v.entry(k).or_insert(fill);
    }
    serde_json::from_value(Value::Object(v)).ok()
}

/// Write the progress file (`writeProgress`): indented by two, keys in the
/// order the window writes them.
pub async fn write_progress(files: &RunFiles, progress: &SequenceProgress) -> Result<(), String> {
    let text = serde_json::to_string_pretty(progress).map_err(|e| e.to_string())?;
    files.write_text(PROGRESS_FILE, &format!("{text}\n")).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_and_writes_in_the_episode_folder() {
        let dir = tempfile::tempdir().unwrap();
        let files = RunFiles::new(Some(dir.path()), "ep1");
        assert_eq!(files.path("sequence.json"), "ep1/sequence.json");
        assert_eq!(files.read_text("sequence.json").await, None);
        assert!(!files.exists("sequence.json").await);
        files.write_text("sequence.json", "{}").await.unwrap();
        assert!(dir.path().join("ep1/sequence.json").exists());
        assert_eq!(
            files.read_text("sequence.json").await.as_deref(),
            Some("{}")
        );
        assert_eq!(
            files.read_bytes("sequence.json").await,
            Some(b"{}".to_vec())
        );
        assert!(files.exists("sequence.json").await);
        assert!(files.write_text("../../x", "no").await.is_err());
        assert_eq!(files.read_text("../../etc/passwd").await, None);
    }

    #[tokio::test]
    async fn has_nothing_without_a_working_folder() {
        let files = RunFiles::new(None, "");
        assert_eq!(files.read_text("a").await, None);
        assert!(!files.exists("a").await);
        assert_eq!(
            files.write_text("a", "x").await.unwrap_err(),
            "No working folder to write a in."
        );
    }

    #[tokio::test]
    async fn round_trips_the_progress_and_fills_out_an_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let files = RunFiles::new(Some(dir.path()), "");
        assert_eq!(read_progress(&files).await, None);
        let mut p = empty_progress("abc");
        p.project = Some("ep1.mlt".into());
        write_progress(&files, &p).await.unwrap();
        let text = files.read_text(PROGRESS_FILE).await.unwrap();
        assert!(text.starts_with("{\n  \"specHash\": \"abc\","));
        assert!(text.ends_with("}\n"));
        assert_eq!(read_progress(&files).await, Some(p));
        // A file from before some parts existed reads with them empty.
        assert_eq!(
            progress_from_text(r#"{"specHash":"h","clips":{}}"#),
            Some(empty_progress("h"))
        );
        assert_eq!(progress_from_text(r#"{"clips":{}}"#), None);
        assert_eq!(progress_from_text("not json"), None);
    }
}
