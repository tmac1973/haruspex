//! The window's side of the record of files the agent made
//! (`haruspex_core::tools::created_files`): the `fs_created_*` commands its hosted
//! tools write and tidy through. Core's own file tools and a job run's writes
//! keep the same record, so a file is a scope's whichever side wrote it.

use haruspex_core::tools::created_files::{self, Deleted, SET_ASIDE};

use super::path::{resolve_in_workdir, workdir_path, workdir_path_for_write};

/// The database the record is kept in.
pub struct CreatedFiles {
    db: crate::db::Database,
}

impl CreatedFiles {
    pub fn from_db(db: crate::db::Database) -> Self {
        Self { db }
    }
}

fn scope_of(scope: &str) -> Result<&str, String> {
    let scope = scope.trim();
    if scope.is_empty() {
        return Err("No conversation to keep track of files for.".into());
    }
    Ok(scope)
}

/// Where `rel_path` stands for `scope`: missing, owned, changed or foreign.
#[tauri::command]
pub fn fs_created_status(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<String, String> {
    let path = resolve_in_workdir(&workdir_path(&workdir)?, &rel_path)?;
    Ok(created_files::status(&state.db, scope_of(&scope)?, &path)
        .word()
        .to_string())
}

/// Record `rel_path` as `scope`'s, as it is now.
#[tauri::command]
pub fn fs_created_note(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<(), String> {
    let path = resolve_in_workdir(&workdir_path(&workdir)?, &rel_path)?;
    created_files::note(&state.db, scope_of(&scope)?, &path)
}

/// Move `rel_path` to the trash, when `scope` made it and nobody changed it.
/// Returns null when the system trash took it, or the working-folder path it
/// was set aside at when the trash refused.
#[tauri::command]
pub fn fs_created_delete(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<Option<String>, String> {
    let root = workdir_path_for_write(&workdir)?;
    let path = resolve_in_workdir(&root, &rel_path)?;
    let went = created_files::delete(
        &state.db,
        scope_of(&scope)?,
        &path,
        &rel_path,
        &root.join(SET_ASIDE),
        created_files::system_trash,
    )?;
    Ok(match went {
        Deleted::Trash => None,
        Deleted::Folder(to) => Some(
            to.strip_prefix(&root)
                .unwrap_or(&to)
                .to_string_lossy()
                .replace('\\', "/"),
        ),
    })
}

/// Move or rename `from` to `to` inside the working folder, under the same rule.
#[tauri::command]
pub fn fs_created_move(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    from: String,
    to: String,
    scope: String,
) -> Result<(), String> {
    let root = workdir_path_for_write(&workdir)?;
    let from_path = resolve_in_workdir(&root, &from)?;
    let to_path = resolve_in_workdir(&root, &to)?;
    created_files::rename(
        &state.db,
        scope_of(&scope)?,
        &from_path,
        &to_path,
        (&from, &to),
    )
}
