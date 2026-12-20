//! Back up Haruspex: no model, one step. Writes an archive into the job's
//! working folder and keeps the newest few there. On the desktop, and on a
//! server with no users, that is the whole instance (what
//! `haruspex-server backup` writes); for a server user it is their own data
//! (what `export-user` writes). The archive comes from the host
//! (`job_backup`).
//!
//! The same pipeline as `src/lib/agent/jobs/types/backup/`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::HaruspexCore;
use crate::job_backup::BackupRequest;
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome};

/// Backups kept when the job says nothing.
pub const DEFAULT_KEEP: u32 = 7;
/// The most backups a job keeps.
pub const MAX_KEEP: u32 = 100;

pub fn plan_step_prompts() -> Vec<String> {
    vec!["Back up".into()]
}

/// How many to keep, from the job's settings: [`DEFAULT_KEEP`] when unset,
/// held to 1..=[`MAX_KEEP`].
fn keep(cfg: &Value) -> u32 {
    cfg.get("keep")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, MAX_KEEP as u64) as u32)
        .unwrap_or(DEFAULT_KEEP)
}

/// The folder the backup goes in: the job's working folder, which has to be
/// there already, outside Haruspex's own data, and, for a server user held
/// to some folders, inside one of them. Canonical.
fn backup_folder(core: &HaruspexCore, user_id: Option<&str>, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Pick a folder to save backups in (the job's working directory).".into());
    }
    if !Path::new(raw).is_absolute() {
        return Err(format!("{raw} isn't a full path."));
    }
    let folder = std::fs::canonicalize(raw).map_err(|e| format!("Can't use {raw}: {e}"))?;
    if !folder.is_dir() {
        return Err(format!("{raw} isn't a folder."));
    }
    let data = std::fs::canonicalize(&core.data_dir).unwrap_or_else(|_| core.data_dir.clone());
    if folder.starts_with(&data) {
        return Err(format!(
            "{raw} is inside Haruspex's own data folder. Pick a folder outside it."
        ));
    }
    if let Some(roots) = core.roots_for(user_id)? {
        if !crate::workspaces::inside(&folder, &roots) {
            return Err(format!(
                "{raw} is outside your folders. An admin can add one in Settings → Users."
            ));
        }
    }
    Ok(folder)
}

/// "412 MB", for the summary.
fn size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// The job's passphrase, from the secret its `passphraseRef` names. `None`
/// when the job has none; an error when it names one that is gone, since the
/// user asked for the secrets to go in.
fn passphrase(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
) -> Result<Option<String>, String> {
    let Some(reference) = cfg.get("passphraseRef").and_then(Value::as_str) else {
        return Ok(None);
    };
    if reference.is_empty() {
        return Ok(None);
    }
    let key = crate::job_backup::passphrase_key(reference)
        .ok_or("The job's passphrase setting is damaged. Set the passphrase again.")?;
    let key = crate::secrets::owned_key(user_id, &key)?;
    match core.secrets.get_secret(&key)? {
        Some(p) if !p.is_empty() => Ok(Some(p)),
        _ => Err("The job's passphrase is gone. Set it again in the job's Back up section.".into()),
    }
}

fn summary(file: &Path, bytes: u64, removed: usize, secrets: Option<usize>) -> String {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.display().to_string());
    let mut out = format!("Saved {name} ({}).", size(bytes));
    match secrets {
        None => {}
        Some(1) => out.push_str(" 1 saved secret sealed in."),
        Some(n) => out.push_str(&format!(" {n} saved secrets sealed in.")),
    }
    match removed {
        0 => {}
        1 => out.push_str(" Removed 1 older backup."),
        n => out.push_str(&format!(" Removed {n} older backups.")),
    }
    out
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = ctx.type_config();
    let user_id = ctx.scope.user_id().map(String::from);
    let folder = backup_folder(&ctx.core, user_id.as_deref(), &ctx.job.working_dir)?;
    let host = ctx.core.job_backup().ok_or("Backups can't be made here.")?;
    let request = BackupRequest {
        folder,
        with_models: user_id.is_none()
            && cfg
                .get("withModels")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        passphrase: passphrase(&ctx.core, user_id.as_deref(), &cfg)?,
        user_id,
        keep: keep(&cfg),
    };

    ctx.check_cancelled()?;
    ctx.emit_progress("Writing the backup");
    // Cancelling the run sets `stop`, and the host stops writing.
    let stop = Arc::new(AtomicBool::new(false));
    let watch = {
        let (cancel, stop) = (ctx.cancel.clone(), stop.clone());
        tokio::spawn(async move {
            cancel.cancelled().await;
            stop.store(true, Ordering::Relaxed);
        })
    };
    let made = tokio::task::spawn_blocking(move || host.back_up(&request, stop)).await;
    watch.abort();
    ctx.check_cancelled()?;
    let done = made.map_err(|e| format!("The backup stopped: {e}"))??;

    let summary = summary(&done.file, done.bytes, done.removed.len(), done.secrets);
    Ok(PipelineOutcome {
        result: Some(json!({
            "file": done.file.display().to_string(),
            "bytes": done.bytes,
            "removed": done.removed,
            "secrets": done.secrets,
            "summary": summary,
        })),
        fallback_step_output: Some(summary),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_must_be_a_full_path_to_one_outside_the_data() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(data.join("inside")).unwrap();
        std::fs::create_dir_all(tmp.path().join("out")).unwrap();
        let db = std::sync::Arc::new(crate::db::InstanceDb::open(&data.join("i.db")).unwrap());
        let core = HaruspexCore::new(crate::HaruspexCoreConfig::headless(db, data.join("models")));
        let folder = |raw: &str| backup_folder(&core, None, raw);

        assert!(folder("  ").unwrap_err().starts_with("Pick a folder"));
        assert!(folder("out").unwrap_err().contains("isn't a full path"));
        assert!(folder(&tmp.path().join("gone").to_string_lossy())
            .unwrap_err()
            .starts_with("Can't use"));
        assert!(folder(&data.join("inside").to_string_lossy())
            .unwrap_err()
            .contains("inside Haruspex's own data folder"));
        assert_eq!(
            folder(&tmp.path().join("out").to_string_lossy()).unwrap(),
            std::fs::canonicalize(tmp.path().join("out")).unwrap()
        );
    }

    #[test]
    fn the_passphrase_comes_from_the_secret_the_job_names() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let mut cfg = crate::HaruspexCoreConfig::headless(db, tmp.path().join("models"));
        cfg.secrets = std::sync::Arc::new(
            crate::secrets::MemorySecretStore::new().with_secret("backup:ab12-cd", "horse"),
        );
        let core = HaruspexCore::new(cfg);
        assert_eq!(passphrase(&core, None, &json!({})).unwrap(), None);
        assert_eq!(
            passphrase(&core, None, &json!({ "passphraseRef": "" })).unwrap(),
            None
        );
        assert_eq!(
            passphrase(&core, None, &json!({ "passphraseRef": "ab12-cd" })).unwrap(),
            Some("horse".into())
        );
        assert!(passphrase(&core, None, &json!({ "passphraseRef": "gone" }))
            .unwrap_err()
            .contains("is gone"));
        assert!(passphrase(&core, None, &json!({ "passphraseRef": "../x" }))
            .unwrap_err()
            .contains("damaged"));
    }

    #[test]
    fn keep_defaults_and_stays_in_range() {
        assert_eq!(keep(&json!({})), DEFAULT_KEEP);
        assert_eq!(keep(&json!({ "keep": 0 })), 1);
        assert_eq!(keep(&json!({ "keep": 3 })), 3);
        assert_eq!(keep(&json!({ "keep": 5000 })), MAX_KEEP);
        assert_eq!(keep(&json!({ "keep": "3" })), DEFAULT_KEEP);
    }

    #[test]
    fn the_summary_names_the_file_its_size_and_what_went() {
        let file = Path::new("/b/haruspex-backup-20261220-030000.tar.gz");
        assert_eq!(
            summary(file, 3 * 1024 * 1024 / 2, 0, None),
            "Saved haruspex-backup-20261220-030000.tar.gz (1.5 MB)."
        );
        assert_eq!(
            summary(file, 412 * 1024 * 1024, 1, None),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB). Removed 1 older backup."
        );
        assert_eq!(
            summary(file, 3 * 1024 * 1024 * 1024, 2, None),
            "Saved haruspex-backup-20261220-030000.tar.gz (3.0 GB). Removed 2 older backups."
        );
        assert_eq!(
            summary(file, 412 * 1024 * 1024, 0, Some(12)),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB). 12 saved secrets sealed in."
        );
    }
}
